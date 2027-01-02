// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the screen needs from alpd's state (`GET live/state`), read from the
//! same wire fields the web console normalises (`ui/live/api.js`). Missing
//! fields mean an older alpd and fall back to safe defaults.

use serde_json::Value;

/// Under this size an archive disk or place gets the small-disk warning
/// (owner 2026-11-29: archive disks above 2 GB are allowed, with a clear
/// warning under 8 GB). The one value for the install list and the Where
/// page; alpd and the installer refuse 2 GB or less.
pub const SMALL_DISK_BYTES: u64 = 8_000_000_000;

/// The worst alert level (ADR 0023): ok < note < action < now < critical.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Note,
    Action,
    Now,
    Critical,
}

impl Level {
    fn from_wire(s: &str) -> Self {
        match s {
            "note" => Level::Note,
            "action" => Level::Action,
            "now" => Level::Now,
            "critical" => Level::Critical,
            _ => Level::Ok,
        }
    }

    /// The user must do something (not only read a note).
    pub fn needs_user(self) -> bool {
        self >= Level::Action
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    /// The console session is open (signed in).
    pub open: bool,
    /// The index waits for the ALP password (first unlock after start).
    pub index_locked: bool,
    /// Seconds to wait after wrong passwords.
    pub wait: u64,
    pub setup_finished: bool,
    pub level: Level,
    /// alpd's plain message for the worst alert, if any.
    pub message: Option<String>,
    pub alerts: usize,
    /// The archive is being opened after the sign-in (`archive.state`
    /// `opening`; owner report 0.2.93: a warning showed meanwhile).
    pub opening: bool,
}

impl Screen {
    /// The sign-in field's name (a text key): an encrypted archive that
    /// could not open by itself at start opens with the
    /// ALP-OS Password.
    pub fn sign_in_key(&self) -> &'static str {
        if self.index_locked {
            "unlock.label"
        } else {
            "pw.label"
        }
    }

    pub fn from_state(w: &Value) -> Self {
        let status = &w["status"];
        Screen {
            open: w["console"]["state"].as_str().unwrap_or("open") == "open",
            index_locked: w["lock"]["state"].as_str() == Some("locked"),
            wait: w["lock"]["retry_after_seconds"].as_u64().unwrap_or(0),
            setup_finished: setup::finished(w),
            level: Level::from_wire(status["level"].as_str().unwrap_or("ok")),
            message: status["message"].as_str().map(str::to_string),
            alerts: w["alerts"]
                .as_array()
                .map_or(0, |a| a.iter().filter(|x| x.is_object()).count()),
            opening: w["archive"]["state"].as_str() == Some("opening"),
        }
    }

    /// Text keys for the home title and line: "All good" unless the user
    /// must act (owner, 2026-11-24).
    pub fn home_keys(&self) -> (&'static str, Option<&'static str>) {
        if self.level.needs_user() {
            ("home.title.attn", None)
        } else if self.opening {
            ("home.title.opening", Some("home.sub.opening"))
        } else {
            ("lock.msg.ok", Some("home.sub.ok"))
        }
    }
}

/// One alert as the screen lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Alert {
    pub level: Level,
    pub key: String,
    pub message: String,
    pub code: Option<String>,
}

/// The archive's disk is unplugged: nothing opens and nothing is saved
/// (the owner, 2026-12-26: told in the bottom bar of every screen).
pub fn disk_away(w: &Value) -> bool {
    let a = &w["archive"];
    let named = a["missing_disks"].as_array().is_some_and(|d| !d.is_empty());
    a["error"]["key"] == "archive.disk_away" || (a["state"] == "missing" && named)
}

/// The icon for a state that needs a look: too hot has its own (owner,
/// 2026-12-24).
pub fn attention_icon(w: &Value) -> &'static str {
    if w["status"]["key"] == "system.too_hot" {
        HEAT_ICON
    } else {
        ATTENTION_ICON
    }
}

pub const ATTENTION_ICON: &str = "dialog-warning-symbolic";
/// A warning sign with a thermometer.
pub const HEAT_ICON: &str = "alp:hazardheat";

/// The wire `alerts` list, worst first (same level: alpd's order).
pub fn alert_list(w: &Value) -> Vec<Alert> {
    let mut list: Vec<Alert> = w["alerts"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|v| v.is_object())
                .map(|v| Alert {
                    level: Level::from_wire(v["level"].as_str().unwrap_or("ok")),
                    key: v["key"].as_str().unwrap_or_default().to_string(),
                    message: v["message"].as_str().unwrap_or_default().to_string(),
                    code: v["code"].as_str().map(str::to_string),
                })
                .collect()
        })
        .unwrap_or_default();
    list.sort_by_key(|a| std::cmp::Reverse(a.level));
    list
}

/// What the settings page shows (read-only; actions go to alpd).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Settings {
    pub release: Option<String>,
    pub build: Option<String>,
    /// The computer's clock, seconds since 1970 (UTC), and whether the
    /// network set it.
    pub clock: Option<(u64, bool)>,
    pub update_supported: bool,
    pub update_current: Option<String>,
    /// A newer version that can be installed, if one was found.
    pub update_newer: Option<String>,
    /// Paired phones: (serial, name, model).
    pub devices: Vec<(String, String, String)>,
}

impl Settings {
    pub fn from_state(w: &Value) -> Self {
        let s = |v: &Value| v.as_str().map(str::to_string);
        let u = &w["update"];
        Settings {
            release: s(&w["system"]["release"]),
            build: s(&w["system"]["build"]),
            clock: w["clock"]["now"]
                .as_u64()
                .map(|n| (n, w["clock"]["synced"].as_bool().unwrap_or(false))),
            update_supported: u["supported"].as_bool().unwrap_or(false),
            update_current: s(&u["current"]),
            update_newer: s(&u["newer"]["version"]),
            devices: w["pairing"]["devices"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter(|d| !d["revoked"].as_bool().unwrap_or(false))
                        .filter_map(|d| {
                            Some((
                                s(&d["serial"])?,
                                s(&d["name"]).unwrap_or_default(),
                                s(&d["model"]).unwrap_or_default(),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

/// The installer as `alpd` passes it on (`alp_installer::view`).
pub mod install {
    use serde_json::Value;

    fn s(v: &Value) -> String {
        v.as_str().unwrap_or_default().to_string()
    }

    fn lines(v: &Value) -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|l| l.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Disk {
        pub name: String,
        pub model: String,
        pub size: String,
        /// Exact size (0: not given): with the model, tells a disk swapped
        /// under the same kernel name apart ([`plan_erases`]).
        pub size_bytes: u64,
        /// The kernel's number of this plug-in (empty: not given).
        pub plugged: String,
        pub usb: bool,
        /// False: greyed out, with [`Disk::reason`].
        pub usable: bool,
        pub can_be_system: bool,
        pub can_be_data: bool,
        /// What is on it now (erased if chosen); empty when blank.
        pub contents: Vec<String>,
        /// Why it is greyed out: translation key and English text.
        pub reason: Option<(String, String)>,
        /// Not usable, but an ALP-OS archive the recovery words can open
        /// again (plan 0.2.8-reopen-archive): never erased.
        pub reopenable: bool,
        /// That old archive is encrypted (`old_encrypted`): it opens only
        /// with its keys. False for an unencrypted one; an old archive from
        /// an alpd that does not say counts as encrypted (fail closed).
        pub old_encrypted: bool,
        /// Disks that may hold the rest of that old archive
        /// (`same_archive`): with ALP-OS put on one, it cannot be restored.
        pub same_archive: Vec<String>,
        /// What the warning says before it is erased, when it is one disk
        /// of an old archive of several (`archive_share`).
        pub archive_line: Option<String>,
        /// Built into the computer (`internal`, the disk rules' test);
        /// `None` from an older alpd that does not say.
        pub internal: Option<bool>,
        /// `ssd`, `hdd`, `usb` (any disk on USB) or `card`, empty when
        /// unknown.
        /// The archive is best kept on a hard disk (owner, 2026-11-25).
        pub kind: String,
        /// An SSD in a USB case: for its picture and its word. [`kind`]
        /// stays `usb`, so no rule or advice changes.
        ///
        /// [`kind`]: Disk::kind
        pub usb_ssd: bool,
        /// A USB disk that answered as a hard disk or an SSD, so not a
        /// stick: it may hold a second copy.
        pub usb_drive: bool,
        /// The kernel calls it removable: a USB stick or a card, not a disk
        /// in a USB case.
        pub removable: bool,
        /// Under 8 GB: the archive fills up fast (owner, 2026-11-29).
        pub small: bool,
        /// The 0.3 disk rules per setup page (`full_system`, `full_archive`,
        /// `live_archive`, `portable`, `restore`), as alp-installer gives
        /// them; `Null` from an older alpd.
        pub offers: Value,
    }

    impl Disk {
        /// May it be one of two disks that both keep everything? Never a
        /// USB stick or a memory card, or a USB disk that did not say what
        /// it is (owner 2026-12-30; alpd checks it too).
        pub fn for_copy(&self) -> bool {
            self.usb_drive || !self.usb && !matches!(self.kind.as_str(), "usb" | "card")
        }

        /// What a setup page may do with this disk: the actions (`use`,
        /// `delete`, `folder`, `restore`, `destroy`) when it may be
        /// picked, none when hidden or locked. A `delete` or `destroy`
        /// goes to [`crate::delete_wizard::Wizard::from_offer`].
        pub fn actions(&self, page: &str) -> Vec<&Value> {
            let o = &self.offers[page];
            if o["show"] != "pick" {
                return Vec::new();
            }
            o["actions"]
                .as_array()
                .map(|a| a.iter().collect())
                .unwrap_or_default()
        }

        /// Shown greyed with this reason key on a page (`start_stick`,
        /// `holds_windows`, ...), or `None`.
        pub fn locked_why(&self, page: &str) -> Option<&str> {
            let o = &self.offers[page];
            (o["show"] == "locked")
                .then(|| o["why"].as_str().unwrap_or(""))
                .filter(|w| !w.is_empty())
        }

        /// Not listed at all on that page (e.g. Restore lists only old
        /// archives).
        pub fn hidden(&self, page: &str) -> bool {
            self.offers[page]["show"] == "hidden"
        }
    }

    /// The disk's kind: alpd's `kind`, else a guess from the transport.
    fn kind(d: &Value) -> String {
        match d["kind"].as_str() {
            Some(k @ ("ssd" | "hdd" | "usb" | "card")) => k.to_string(),
            _ => match d["transport"].as_str() {
                Some("usb") => "usb".into(),
                Some("nvme") => "ssd".into(),
                _ => String::new(),
            },
        }
    }

    /// `GET install/disks`: every disk, in alpd's order.
    /// What is on a disk, in plain words (UX review 0.2.86, P1 setup 2):
    /// "empty", "has Windows on it", "has files on it ("PHOTOS")" instead
    /// of `ntfs "Windows" (511 GB)`. English key words; the page asks the
    /// catalog with these keys: `disk.has.<kind>`.
    pub fn plain_contents(contents: &[String]) -> (&'static str, Option<String>) {
        if contents.is_empty() {
            return ("empty", None);
        }
        let mut label = None;
        let mut kind = "files";
        for c in contents {
            if c.contains("ALP-OS install") {
                return ("alp_install", None);
            }
            let fs = c
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_lowercase();
            let l = c
                .split('"')
                .nth(1)
                .map(str::to_string)
                .filter(|l| !l.is_empty());
            if l.as_deref()
                .is_some_and(|l| l.to_lowercase().contains("windows"))
            {
                return ("windows", None);
            }
            if fs == "bitlocker" {
                return ("bitlocker", None);
            }
            let k = match fs.as_str() {
                "ext2" | "ext3" | "ext4" | "btrfs" | "xfs" | "f2fs" => "linux",
                "apfs" | "hfs" | "hfsplus" => "mac",
                _ => "files",
            };
            if kind == "files" {
                kind = k;
            }
            if label.is_none() {
                label = l;
            }
        }
        (kind, label)
    }

    pub fn disks(w: &Value) -> Vec<Disk> {
        w["disks"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|d| d.is_object())
                    .map(|d| {
                        let roles = lines(&d["roles"]);
                        let has = |r: &str| roles.iter().any(|x| x == r);
                        let usable = d["usable"].as_bool().unwrap_or(false);
                        Disk {
                            name: s(&d["name"]),
                            model: s(&d["model"]),
                            size: s(&d["size"]),
                            size_bytes: d["size_bytes"].as_u64().unwrap_or(0),
                            plugged: s(&d["plugged"]),
                            usb: d["transport"] == "usb",
                            usable,
                            can_be_system: usable && (has("system") || has("system_and_data")),
                            can_be_data: usable && has("data"),
                            contents: lines(&d["contents"]),
                            reason: (!usable)
                                .then(|| (s(&d["reason"]["key"]), s(&d["reason"]["text"]))),
                            reopenable: !usable && d["reopenable"].as_bool().unwrap_or(false),
                            internal: d["internal"].as_bool(),
                            old_encrypted: !usable
                                && d["reopenable"].as_bool().unwrap_or(false)
                                && d["old_encrypted"].as_bool().unwrap_or(true),
                            same_archive: lines(&d["same_archive"]),
                            archive_line: crate::delete_wizard::archive_line(&d["archive_share"]),
                            kind: kind(d),
                            usb_ssd: d["ssd"] == true,
                            usb_drive: d["usb_drive"] == true,
                            removable: d["removable"] == true,
                            small: d["size_bytes"]
                                .as_u64()
                                .is_some_and(|b| b > 0 && b < super::SMALL_DISK_BYTES),
                            offers: d["offers"].clone(),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Plan {
        /// (name, model, size, contents) of every disk that is erased.
        pub erases: Vec<(String, String, String, Vec<String>)>,
        /// Some erased disk holds files: strong warning and the slide.
        pub strong_warning: bool,
        pub usable: String,
        /// `none`, `bit_rot_only` or `disk_failure`.
        pub protection: String,
        /// Sent back with `install/start`: the installer refuses when the
        /// disks changed after this plan was shown.
        pub confirm_token: String,
        /// Old archive disks opened again with the recovery words (kept).
        pub reopen: Vec<String>,
        /// The photos disks are chosen after the restart (`archive`
        /// `choose`, ADR 0032): no pool yet, so no space or protection.
        pub archive_later: bool,
        /// (name, model, exact size) of every disk erased, as `erases`.
        pub erase_ids: Vec<(String, String, u64)>,
        /// The pool's data profile (`dup`, `raid1`, ...; empty: no pool).
        pub data_profile: String,
    }

    /// `POST install/plan`.
    pub fn plan(w: &Value) -> Plan {
        Plan {
            erases: w["erases"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|e| {
                            (
                                s(&e["name"]),
                                s(&e["model"]),
                                s(&e["size"]),
                                lines(&e["contents"]),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
            // Unknown means warn: never skip the slide by mistake.
            strong_warning: w["strong_warning"].as_bool().unwrap_or(true),
            usable: s(&w["pool"]["usable"]),
            protection: s(&w["pool"]["protection"]),
            confirm_token: s(&w["confirm_token"]),
            reopen: lines(&w["reopen"]),
            archive_later: w["archive"].as_str() == Some("choose"),
            erase_ids: w["erases"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|e| {
                            (
                                s(&e["name"]),
                                s(&e["model"]),
                                e["size_bytes"].as_u64().unwrap_or(0),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
            data_profile: s(&w["pool"]["data_profile"]),
        }
    }

    /// The restore picked on a stick's card starts without asking again
    /// only when the fresh plan erases nothing and opens exactly the disks
    /// of that old archive again (any order); anything else is refused
    /// (nothing is shown for confirming: a restore never erases).
    pub fn reopen_starts_unasked(p: &Plan, disks: &[String]) -> bool {
        p.erases.is_empty()
            && p.erase_ids.is_empty()
            && !disks.is_empty()
            && p.reopen.len() == disks.len()
            && disks.iter().all(|d| p.reopen.contains(d))
            && !p.confirm_token.is_empty()
    }

    /// The erase the person confirmed starts without asking again only when
    /// the fresh plan [`plan_erases`] exactly these disks and carries the
    /// token of the plan that was agreed to (`agreed`): a disk of the same
    /// model and size in the same place has another one. With no such plan
    /// (the first setup's single list) it starts only on empty disks.
    /// Anything else is shown for confirming.
    pub fn plan_starts_unasked(
        p: &Plan,
        disks: &[super::place::Erasable],
        all_space: bool,
        agreed: &str,
    ) -> bool {
        plan_erases(p, disks, all_space)
            && match agreed {
                "" => disks.iter().all(|d| d.contents.is_empty()),
                token => p.confirm_token == token,
            }
    }

    /// Does the plan erase exactly these disks (any order), each the same
    /// one (name, model and exact size) with the contents confirmed, and
    /// make two of them a mirror (`raid1`), or with `all_space` one big
    /// space?
    pub fn plan_erases(p: &Plan, disks: &[super::place::Erasable], all_space: bool) -> bool {
        let same = |e: &super::place::Erasable| {
            e.size_bytes > 0
                && p.erases
                    .iter()
                    .any(|(name, _, _, contents)| *name == e.disk && *contents == e.contents)
                && p.erase_ids.iter().any(|(name, model, bytes)| {
                    *name == e.disk && *model == e.model && *bytes == e.size_bytes
                })
        };
        let profile_ok = match disks.len() {
            1 => true,
            2 => p.data_profile == if all_space { "single" } else { "raid1" },
            _ => false,
        };
        profile_ok
            && p.erases.len() == disks.len()
            && p.erase_ids.len() == disks.len()
            && disks.iter().all(same)
            && p.erases
                .iter()
                .all(|(name, ..)| disks.iter().any(|e| e.disk == *name))
    }

    /// The plan's words for a disk that holds an old ALP-Archive and
    /// nothing else (alp-hw `verdict`): what the person confirmed destroying.
    pub fn is_old_archive(contents: &[String]) -> bool {
        contents == ["an old ALP-Archive"]
    }

    /// Demo 0.28 has no list of disks between the disk cards and the next
    /// question: "Ready to set up" names them, and only that page sends
    /// them. The list is left out only when the person has already said yes
    /// to everything the plan deletes: each disk is the one the cards showed
    /// (name, model, exact size and what is on it), and it is empty or went
    /// through the delete screens (`confirmed`). A disk with a system on it
    /// (Windows, macOS) comes without its contents in the list; the delete
    /// screens named that system, so there the yes counts for the same disk.
    /// Anything else is shown.
    pub fn plan_was_agreed(p: &Plan, shown: &[Disk], confirmed: &[String]) -> bool {
        !p.erases.is_empty()
            && p.erases.len() == p.erase_ids.len()
            && !p.confirm_token.is_empty()
            && p.erases.iter().all(|(name, _, _, contents)| {
                shown.iter().any(|d| {
                    d.name == *name
                        && d.size_bytes > 0
                        && (d.contents == *contents
                            || (!d.usable
                                && d.contents.is_empty()
                                && confirmed.contains(name)
                                && (!d.reopenable || is_old_archive(contents))))
                        && p.erase_ids.iter().any(|(n, model, bytes)| {
                            n == name && *model == d.model && *bytes == d.size_bytes
                        })
                }) && (contents.is_empty() || confirmed.contains(name))
            })
    }

    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Job {
        pub running: bool,
        pub percent: u8,
        pub key: String,
        pub message: String,
        /// `ok` or an `ALP-INST-*` code once finished.
        pub result: Option<String>,
        pub detail: String,
        /// ALP-OS itself goes on a disk; no: only the archive's disks.
        pub installs: Option<bool>,
    }

    /// `state.install`: whether this system can install, and the job.
    pub fn state(w: &Value) -> (bool, Option<Job>) {
        let i = &w["install"];
        let job = i["job"].as_object().map(|_| {
            let j = &i["job"];
            Job {
                running: j["running"].as_bool().unwrap_or(false),
                percent: j["percent"].as_u64().unwrap_or(0).min(100) as u8,
                key: s(&j["key"]),
                message: s(&j["message"]),
                result: j["result"].as_str().map(str::to_string),
                detail: s(&j["detail"]),
                installs: j["installs"].as_bool(),
            }
        });
        (i["available"].as_bool().unwrap_or(false), job)
    }
}

/// First start of the installed system (plan `0.2.8-first-start.md`,
/// step 4): password, then the archive is made on the installer's disks,
/// then the recovery code, then a phone. Which step the state asks for.
pub mod setup {
    use serde_json::Value;

    #[derive(Debug, Clone, PartialEq)]
    pub enum Step {
        /// Running from a USB stick, nothing set up: where ALP-OS lives
        /// (install on a disk, or keep running from the stick). Comes
        /// first: nothing secret carries over to an installed disk.
        Place,
        /// Installed on a disk from this stick: remove it and restart;
        /// setup goes on on the installed disk.
        Installed,
        /// No password yet (`lock.state` `setup`).
        Password,
        /// The archive is being made on the chosen disks (or must be).
        Pool {
            /// Start `archive/create-pool` (nothing running, nothing failed).
            start: bool,
            percent: u8,
            message: String,
            /// Why it stopped; a retry resumes (alpd's error message).
            failed: Option<String>,
            /// It stopped because a disk of the old archive is missing.
            one_missing: bool,
            /// alpd can still stop it (`archive/cancel`): a plain folder
            /// being made on the stick. Making the encrypted pool cannot
            /// be stopped (alpd runs it to the end).
            stoppable: bool,
        },
        /// The installer kept old archive disks (`pool` `reopen`): type the
        /// recovery words to open them (`archive/reopen-pool`).
        Words {
            /// The `archive.reopen` job runs.
            running: bool,
            percent: u8,
            message: String,
            /// The job failed: alpd's error key (`recovery.wrong`: the words
            /// do not open it, nothing changed) and message. A retry resumes.
            failed: Option<(String, String)>,
        },
        /// Running from the stick with no archive yet (owner 2026-11-29,
        /// the 0.2.7 "where" page): choose the disk for the archive. A
        /// plain folder on the disk's own file system (nothing erased), or
        /// with encryption also a protected pool on erased disks.
        Where {
            /// The last `archive.create` of a folder failed (alpd's words).
            failed: Option<String>,
            /// `setup.skipped` now: "Later" adds `where` to it.
            skipped: Vec<String>,
            /// Encryption was chosen ([`locked_files`]): the protected pool
            /// on erased disks is offered too.
            locked: bool,
        },
        /// Installed system, password set, the photos disks not chosen yet
        /// (`pool` `choose`, ADR 0032): the install pages in their
        /// first-start form (a screen restart after the password, or the
        /// disks could not be prepared).
        Disks,
        Recovery,
        Phone,
        /// Setup v3 (ADR 0034): installed from this stick, the archive on
        /// the installed disks is being prepared still from the stick
        /// (`setup.place` `preparing`).
        Preparing(Prep),
    }

    /// Where installing and preparing are (`install.job`, `install.target`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum Prep {
        /// The installer runs.
        Installing { percent: u8, message: String },
        /// Installed; `install/prepare` is not sent yet.
        Start,
        /// The archive is being prepared (alpd's progress line).
        Running(String),
        /// Preparing stopped (alpd's words and code).
        Failed(String),
        /// Encrypting: the recovery words wait to be written down.
        Words,
        /// Done; `install/finish` closes everything.
        Ready,
    }

    /// The password answer on this screen (setup v3).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PwChoice {
        /// Not answered yet.
        Unset,
        /// Typed and checked (held in memory, not sent).
        Set,
        /// "Continue without a password", confirmed with the slide.
        NoPassword,
    }

    /// Encryption needs a system password (owner 2026-12-05). One not
    /// chosen yet is fine: the lock page comes before it (demo 0.28), and
    /// setup asks for it next.
    pub fn can_encrypt(pw: PwChoice) -> bool {
        pw != PwChoice::NoPassword
    }

    /// The lock page (demo 0.28): the question with its two cards, and
    /// "Pay Attention!" when the files are to be encrypted.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum LockView {
        /// "Do you want to lock your ALP-Archive?", unlocked by default.
        Choose,
        /// "Pay Attention!": what opens an encrypted archive.
        Attention,
    }

    /// The view after Continue (`None`: the answer is given, the page is
    /// done). An encrypted archive is only chosen after "Pay Attention!".
    pub fn lock_next(view: LockView, encrypt: bool) -> Option<LockView> {
        (view == LockView::Choose && encrypt).then_some(LockView::Attention)
    }

    /// The view Back goes to (`None`: leave the page).
    pub fn lock_back(view: LockView) -> Option<LockView> {
        (view == LockView::Attention).then_some(LockView::Choose)
    }

    /// The whole disk on the stick (a pool, also a mirror of two) is always
    /// encrypted (ADR 0029), so it needs a system password.
    pub fn whole_disk_allowed(pw: PwChoice) -> bool {
        can_encrypt(pw)
    }

    /// The encrypt answer after the password answer changed: "encrypt" is
    /// cleared when there is no password any more (the only answer an
    /// earlier change can make impossible); every other answer stays.
    pub fn encrypt_after(pw: PwChoice, encrypt: Option<bool>) -> Option<bool> {
        match encrypt {
            Some(true) if !can_encrypt(pw) => None,
            e => e,
        }
    }

    /// Coming back to the password page shows "System password already
    /// set" (or no password chosen) with a Change button, never empty
    /// fields.
    pub fn password_set(pw: PwChoice) -> bool {
        pw != PwChoice::Unset
    }

    /// [`Prep`] from alpd's state.
    pub fn prep_of(w: &Value) -> Prep {
        let job = &w["install"]["job"];
        if job["running"].as_bool() == Some(true) {
            return Prep::Installing {
                percent: job["percent"].as_u64().unwrap_or(0).min(100) as u8,
                message: job["message"].as_str().unwrap_or_default().to_string(),
            };
        }
        let t = &w["install"]["target"];
        match t["state"].as_str() {
            Some("running") => Prep::Running(t["message"].as_str().unwrap_or_default().to_string()),
            Some("failed") => {
                let e = &t["error"];
                Prep::Failed(format!(
                    "{} ({})",
                    e["message"].as_str().unwrap_or_default(),
                    e["code"].as_str().unwrap_or_default()
                ))
            }
            Some("words") => Prep::Words,
            Some("ready" | "done") => Prep::Ready,
            _ => Prep::Start,
        }
    }

    /// The archive's files are locked (owner 2026-11-29): only then is
    /// there a recovery code. alpd says so for an open archive
    /// (`archive.encrypted`); before that the protection level decides
    /// (`password` and `strong`, the 0.2.7 rule `encrypted(S)`).
    pub fn locked_files(w: &Value) -> bool {
        w["archive"]["encrypted"].as_bool().unwrap_or_else(|| {
            matches!(
                w["lock"]["protection"].as_str(),
                Some("password" | "strong")
            )
        })
    }

    /// Only the ALP-OS Password opens this stick's index (and so a locked
    /// archive): protection `password` or `strong`. An unprotected stick
    /// (`none`, `console`) opens by itself at start.
    pub fn needs_password(w: &Value) -> bool {
        matches!(
            w["lock"]["protection"].as_str(),
            Some("password" | "strong")
        )
    }

    /// The setup is over (`complete` is alpd's older word for it).
    pub fn finished(w: &Value) -> bool {
        w["setup"]["finished"] == true || w["setup"]["complete"] == true
    }

    /// The setup step for alpd's state.
    pub fn step(w: &Value) -> Option<Step> {
        step_with(w, false)
    }

    /// [`step`], with `kept_stick`: "Keep running from this USB stick" was
    /// just picked on this screen (no disk chosen there any more). alpd
    /// still says `choose` until the password is set, so the protect and
    /// password pages come next.
    pub fn step_with(w: &Value, kept_stick: bool) -> Option<Step> {
        // `setup.place` (alpd 0.2.8): checked before everything else.
        match w["setup"]["place"].as_str() {
            Some("choose") if !kept_stick => return Some(Step::Place),
            Some("installed") => return Some(Step::Installed),
            Some("preparing") => return Some(Step::Preparing(prep_of(w))),
            _ => {}
        }
        if w["lock"]["state"].as_str() == Some("setup") {
            return Some(Step::Password);
        }
        if finished(w) || w["console"]["state"].as_str() != Some("open") {
            return None;
        }
        let a = &w["archive"];
        let job = &a["job"];
        // An old archive kept by the installer: the words, not a new one.
        let reopening = job["id"].as_str() == Some("archive.reopen")
            && matches!(
                job["state"].as_str(),
                Some("running" | "cancelling" | "failed")
            );
        if reopening || w["pool"].as_str() == Some("reopen") {
            let state = job["state"].as_str().unwrap_or("");
            let mine = job["id"].as_str() == Some("archive.reopen");
            return Some(Step::Words {
                running: mine && matches!(state, "running" | "cancelling"),
                percent: job["percent"].as_u64().unwrap_or(0).min(100) as u8,
                message: if mine {
                    job["message"].as_str().unwrap_or_default().to_string()
                } else {
                    String::new()
                },
                failed: (mine && state == "failed").then(|| {
                    (
                        job["error"]["key"].as_str().unwrap_or_default().to_string(),
                        job["error"]["message"]
                            .as_str()
                            .or(job["message"].as_str())
                            .unwrap_or_default()
                            .to_string(),
                    )
                }),
            });
        }
        // The installed system still waits for its photos disks.
        if w["pool"].as_str() == Some("choose") {
            return Some(Step::Disks);
        }
        let skipped = |name: &str| {
            w["setup"]["skipped"]
                .as_array()
                .is_some_and(|s| s.iter().any(|v| v.as_str() == Some(name)))
        };
        // Running from the stick without a pool: the archive is a folder
        // made by `archive/create` (the Where page), never `create-pool`.
        let folder = w["hardware"]["on_stick"].as_bool() == Some(true)
            && w["pool"].as_str().unwrap_or("none") == "none";
        let where_step = |failed: Option<String>| Step::Where {
            failed,
            locked: locked_files(w),
            skipped: w["setup"]["skipped"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
        };
        if job["id"].as_str() == Some("archive.create") || w["pool"].as_str() == Some("waiting") {
            // Another job's end says nothing about the archive's disks.
            let none = Value::Null;
            let job = if job["id"] == "archive.create" {
                job
            } else {
                &none
            };
            let state = job["state"].as_str().unwrap_or("");
            let running = matches!(state, "running" | "cancelling");
            if folder && !running && a["state"].as_str() != Some("open") {
                // A folder that failed: back to the Where page with why.
                if state == "failed" && !skipped("where") {
                    return Some(where_step(Some(
                        job["error"]["message"]
                            .as_str()
                            .or(job["message"].as_str())
                            .unwrap_or_default()
                            .to_string(),
                    )));
                }
            } else {
                let failed = (state == "failed").then(|| {
                    job["error"]["message"]
                        .as_str()
                        .or(job["message"].as_str())
                        .unwrap_or_default()
                        .to_string()
                });
                if running || failed.is_some() || w["pool"].as_str() == Some("waiting") {
                    return Some(Step::Pool {
                        start: !running
                            && failed.is_none()
                            && w["pool"].as_str() == Some("waiting"),
                        percent: job["percent"].as_u64().unwrap_or(0).min(100) as u8,
                        message: job["message"].as_str().unwrap_or_default().to_string(),
                        one_missing: failed.is_some()
                            && job["error"]["key"].as_str()
                                == Some(crate::restore_view::ONE_MISSING),
                        failed,
                        stoppable: folder
                            && job["id"].as_str() == Some("archive.create")
                            && state == "running",
                    });
                }
            }
        }
        if folder
            && matches!(a["state"].as_str().unwrap_or("none"), "none" | "failed")
            && !skipped("where")
        {
            return Some(where_step(None));
        }
        // The recovery words only when the files are locked (owner 2026-11-29).
        if a["state"].as_str() == Some("open")
            && a["recovery"].as_str() != Some("set")
            && !skipped("recovery")
            && locked_files(w)
            // New words would be written to the disk that is left.
            && a["error"]["key"].as_str() != Some("archive.look_only")
        {
            return Some(Step::Recovery);
        }
        // Phones connect to the photo service, which starts only once the
        // archive is open (laptop report 0.2.88: after "Later" the phone
        // step showed a code no phone could use). No archive yet: setup
        // waits on the home screen, and comes back to the phone step once
        // an archive is made from Settings.
        if !phones_can_connect(w) {
            return None;
        }
        Some(Step::Phone)
    }

    /// The archive is open, so the photo service a phone talks to runs
    /// (alpd refuses `pair/open` otherwise, `pair.no_archive`).
    pub fn phones_can_connect(w: &Value) -> bool {
        w["archive"]["state"].as_str() == Some("open")
    }

    /// The page the password step shows (0.2.89 order: the photos' place,
    /// then the password, then encrypt or keep open; the password is sent
    /// last). alpd says `Password` until it is saved, so
    /// this comes from what was answered on the screen, never from a
    /// state read alone (laptop report 0.2.88: an empty password form came
    /// back while the password was being saved, then setup moved on by
    /// itself).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PwPage {
        /// What the archive is called (demo 0.28 `name`), before the
        /// password.
        Name,
        /// Type the password (twice).
        Password,
        /// Where the photos are kept (the Where page, before-password form).
        Where,
        /// Encrypt the photos, or keep them open.
        Protect,
        /// "Ready to set up" (UX strategy 0.2.89, owner 2026-12-12): every
        /// answer in plain words; the only page that sends them, so nothing
        /// is written or erased before it.
        Summary,
        /// The password is being saved, or its disk answer applied: a
        /// "please wait" line, no form.
        Saving,
    }

    /// What the screen holds for [`password_page`].
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct PwAnswers {
        /// The password was typed and checked, not sent yet.
        pub held: bool,
        /// `password/setup` is out, or it was accepted and the disk answer
        /// is still being applied.
        pub saving: bool,
        /// The disk question is part of this setup (running from the
        /// stick, installing, or an installed system choosing its disks).
        pub place: bool,
        /// The disk question was answered (a disk, the whole disk, or Later).
        pub chosen: bool,
        /// The new archive still has to be named. Never for an old one that
        /// is opened again: it has its own name.
        pub unnamed: bool,
        /// Encrypt or keep open was answered.
        pub encrypt: bool,
    }

    /// Setup order (demo 0.28): where the archive goes first, then encrypt
    /// or keep open, then its name and the ALP-OS Password.
    pub fn password_page(a: PwAnswers) -> PwPage {
        if a.saving {
            PwPage::Saving
        } else if a.place && !a.chosen {
            PwPage::Where
        } else if !a.encrypt {
            PwPage::Protect
        } else if a.unnamed {
            PwPage::Name
        } else if !a.held {
            PwPage::Password
        } else {
            PwPage::Summary
        }
    }

    /// After a restart between the saved password and the archive's
    /// place (the pick lived only on the screen): show the ways page again
    /// ("How do you want to set up ALP-OS and Archive?"). Not when this run
    /// sent the password (its own flow goes on), when the stick's cards
    /// are in use, when making the place failed (the Where page says why),
    /// when the place was skipped ("Later"), or while the ways, cards or
    /// Where pages already show (the person is choosing there). An
    /// ordinary password save whose answer was lost looks like a restart:
    /// that pick was lost anyway, so choosing again is right.
    pub fn ways_after_restart(
        step: &Step,
        sent_this_run: bool,
        stick_cards: bool,
        choosing: bool,
    ) -> bool {
        match step {
            Step::Where {
                failed: None,
                skipped,
                ..
            } => {
                !skipped.iter().any(|s| s == "where") && !sent_this_run && !stick_cards && !choosing
            }
            _ => false,
        }
    }

    /// While the password is saved ([`PwAnswers::saving`]), a state read
    /// that still says `Password` (not saved yet) or `Where` (saved, the
    /// disk answer not applied yet) keeps the "please wait" page: the
    /// answers given stay, nothing is asked twice. An archive that could not
    /// be made ends the wait: the Where page says why. (It can fail between
    /// two state reads, so that no read ever showed it running.)
    pub fn saving_holds(step: &Step) -> bool {
        matches!(step, Step::Password | Step::Where { failed: None, .. })
    }

    /// Where the screen's `password/setup` request is, for
    /// [`holds_signed_out`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PwSave {
        /// Not saving a password (or it was refused).
        Idle,
        /// `password/setup` is out this long, no answer yet.
        Out(std::time::Duration),
        /// Accepted this long ago; setup still waits for the next step.
        Answered(std::time::Duration),
    }

    /// How long after `password/setup` answered a signed-out state read
    /// may still arrive: one asked before the session cookie came.
    pub const SIGNED_OUT_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

    /// How long a `password/setup` that has not answered may hold signed-out
    /// states: the request's own limit plus the grace. A worker that died
    /// without an answer (a panic) never holds them for ever (review).
    pub const OUT_LIMIT: std::time::Duration = std::time::Duration::from_secs(
        crate::api::SLOW_TIMEOUT.as_secs() + SIGNED_OUT_GRACE.as_secs(),
    );

    /// `password/setup` mounts the new index before it answers with the
    /// session cookie, so state reads in between say the console is signed
    /// out (`console.state` `locked`). That is the setup's own wait, not a
    /// sign-in: the screen keeps its "please wait" page and every answer
    /// given (laptop report 0.2.93: the sign-in page flashed, the disk
    /// answer was dropped, nothing was erased and the Where page came back).
    pub fn holds_signed_out(w: &Value, save: PwSave) -> bool {
        let signed_out = w["console"]["state"].as_str().unwrap_or("open") != "open";
        signed_out
            && match save {
                PwSave::Idle => false,
                PwSave::Out(t) => t < OUT_LIMIT,
                PwSave::Answered(t) => t < SIGNED_OUT_GRACE,
            }
    }

    /// How a setup page can be left (owner 2026-12-14): a Back button on
    /// every page; after the point of no return ("Set up ALP-OS" on the
    /// summary, ADR 0034 #2) a Cancel only while alpd can still stop the
    /// work, otherwise plain words why going back is not possible.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Leave {
        /// Back to the page before; no answer is lost.
        Back,
        /// alpd can still stop the work (`archive/cancel`).
        Cancel,
        /// Neither: the text key says why, in plain words.
        Stay(&'static str),
    }

    /// A setup page after the point of no return.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum After {
        /// The installer erases and writes the chosen disks.
        Installing,
        /// The archive is prepared on the installed disks, from the stick
        /// (`install/prepare` .. `install/finish`).
        Preparing,
        /// The archive is being made (`archive/create`, `create-pool`).
        Making { stoppable: bool },
        /// "ALPArchive is installed": remove the stick, restart.
        Installed,
        /// The recovery words, shown once.
        Words,
        /// Three of the words typed back.
        WordsCheck,
        /// An old archive kept by the installer: its recovery words.
        Reopen,
        /// "All ready! Connect a phone?"
        Phone,
    }

    /// The page after the point of no return for a setup step
    /// (`checking`: the typed-back page of the words is shown). `None`:
    /// a page before it, where Back is always free (nothing sent yet).
    pub fn after_of(step: &Step, checking: bool) -> Option<After> {
        Some(match step {
            Step::Preparing(Prep::Installing { .. }) => After::Installing,
            Step::Preparing(Prep::Words) | Step::Recovery if checking => After::WordsCheck,
            Step::Preparing(Prep::Words) | Step::Recovery => After::Words,
            Step::Preparing(_) => After::Preparing,
            Step::Pool { stoppable, .. } => After::Making {
                stoppable: *stoppable,
            },
            Step::Installed => After::Installed,
            Step::Words { .. } => After::Reopen,
            Step::Phone => After::Phone,
            Step::Place | Step::Password | Step::Where { .. } | Step::Disks => return None,
        })
    }

    /// How a page after the point of no return can be left.
    pub fn leave_after(page: After) -> Leave {
        match page {
            // The same words again: nothing is made twice.
            After::WordsCheck => Leave::Back,
            // The unfinished folder is removed; the place is chosen again.
            After::Making { stoppable: true } => Leave::Cancel,
            After::Making { stoppable: false } => Leave::Stay("setup.noback.making"),
            After::Installing => Leave::Stay("setup.noback.installing"),
            After::Preparing => Leave::Stay("setup.noback.preparing"),
            After::Installed => Leave::Stay("setup.noback.installed"),
            After::Words => Leave::Stay("setup.noback.words"),
            After::Reopen => Leave::Stay("setup.noback.reopen"),
            After::Phone => Leave::Stay("setup.noback.phone"),
        }
    }

    /// The three word positions `recovery/create` asks to type back.
    pub fn asked(answer: &Value) -> Option<[usize; 3]> {
        let a = answer["check"].as_array()?;
        let v = a
            .iter()
            .map(|n| usize::try_from(n.as_u64()?).ok())
            .collect::<Option<Vec<usize>>>()?;
        match v.as_slice() {
            [x, y, z] if v.iter().all(|n| (1..=15).contains(n)) => Some([*x, *y, *z]),
            _ => None,
        }
    }

    /// The phone step's "connected" line: a phone fully connected, that
    /// is paired with the ALPArchive app (`pairing.devices`, not revoked)
    /// and signed in to the photo service with it (`connected`, ADR 0033
    /// §17, owner decision 2026-12-14). The name, empty when it has none;
    /// `None` while no phone is fully connected.
    pub fn connected_phone(w: &Value) -> Option<String> {
        let name = |d: &Value| {
            ["name", "model"]
                .iter()
                .filter_map(|k| d[*k].as_str())
                .map(str::trim)
                .find(|n| !n.is_empty())
                .unwrap_or_default()
                .to_string()
        };
        w["pairing"]["devices"]
            .as_array()?
            .iter()
            .find(|d| {
                !d["revoked"].as_bool().unwrap_or(false)
                    && d["serial"].is_string()
                    && d["connected"].as_bool().unwrap_or(false)
            })
            .map(name)
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn pairing_waits_for_the_gallery() {
            use crate::model::pairing::{wait, waits};
            let w = serde_json::json!({"pairing": {"wait":
                {"key": "pair.gallery_starting", "message": "Still starting."}}});
            let (key, message) = wait(&w).unwrap();
            assert_eq!(message, "Still starting.");
            assert!(waits(&key) && waits("pair.gallery_stopped"));
            assert!(waits("pair.password_late") && waits("pair.gallery_ask"));
            assert!(!waits("pair.no_archive"));
            assert_eq!(wait(&serde_json::json!({"pairing": {"wait": null}})), None);
        }

        #[test]
        fn the_ways_page_comes_back_only_after_a_restart() {
            use super::{Step, ways_after_restart};
            let w = |failed: Option<&str>, skipped: &[&str]| Step::Where {
                failed: failed.map(str::to_string),
                skipped: skipped.iter().map(|s| s.to_string()).collect(),
                locked: false,
            };
            // A restart: nothing sent in this run, nothing showing.
            assert!(ways_after_restart(&w(None, &[]), false, false, false));
            assert!(ways_after_restart(
                &w(None, &["recovery"]),
                false,
                false,
                false
            ));
            // This run's own flow, the cards, or a page already chosen on.
            assert!(!ways_after_restart(&w(None, &[]), true, false, false));
            assert!(!ways_after_restart(&w(None, &[]), false, true, false));
            assert!(!ways_after_restart(&w(None, &[]), false, false, true));
            // A failed place (its reason shows) or "Later".
            assert!(!ways_after_restart(&w(Some("x"), &[]), false, false, false));
            assert!(!ways_after_restart(
                &w(None, &["where"]),
                false,
                false,
                false
            ));
            // Other steps never.
            assert!(!ways_after_restart(&Step::Password, false, false, false));
        }
    }
}

/// The places for the archive on the Where page (alpd's
/// `archive/candidates`, the 0.2.7 web page's list).
/// Settings > About > Security (owner 2026-12-12): a padlock that always
/// matches the archive's real protection, with words (never colour only).
pub mod security {
    use serde_json::Value;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Security {
        /// Encrypted: opens with the ALP-OS Password or the recovery words.
        Encrypted,
        /// Not encrypted: anyone with the disk can open the files.
        Open,
        /// Locked: the ALP-OS Password opens it.
        Locked,
        /// No archive disk to check (missing, not set up yet, failed).
        Unknown,
    }

    impl Security {
        /// The padlock icon, its tone class word and the text key.
        pub fn parts(self) -> (&'static str, &'static str, &'static str) {
            match self {
                Self::Encrypted => ("channel-secure-symbolic", "blue", "about.sec.encrypted"),
                Self::Open => ("changes-allow-symbolic", "warn", "about.sec.open"),
                Self::Locked => ("system-lock-screen-symbolic", "grey", "about.sec.locked"),
                Self::Unknown => ("dialog-question-symbolic", "grey", "about.sec.unknown"),
            }
        }
    }

    pub fn of(w: &Value) -> Security {
        if w["lock"]["state"].as_str() == Some("locked") {
            return Security::Locked;
        }
        if w["archive"]["state"].as_str() != Some("open") {
            return Security::Unknown;
        }
        match w["archive"]["encrypted"].as_bool() {
            Some(true) => Security::Encrypted,
            Some(false) => Security::Open,
            None => Security::Unknown,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use serde_json::json;

        #[test]
        fn the_padlock_follows_the_archive() {
            let w = |lock: &str, st: &str, enc: Value| json!({"lock": {"state": lock}, "archive": {"state": st, "encrypted": enc}});
            assert_eq!(of(&w("open", "open", json!(true))), Security::Encrypted);
            assert_eq!(of(&w("open", "open", json!(false))), Security::Open);
            assert_eq!(of(&w("locked", "open", json!(true))), Security::Locked);
            assert_eq!(of(&w("open", "missing", json!(null))), Security::Unknown);
            assert_eq!(of(&w("open", "open", json!(null))), Security::Unknown);
        }
    }
}

pub mod place {
    use serde_json::Value;

    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Place {
        pub partuuid: String,
        /// Kernel name of the disk it is on (`sdb`): ties it to the disk
        /// list of `install/disks`.
        pub disk: String,
        /// The name to show: the volume label, else the partition name.
        pub title: String,
        /// Disk model, size and file system, as one line.
        pub line: String,
        pub size_bytes: u64,
        pub free_bytes: u64,
        /// Room the archive can grow into (`max_size_bytes`).
        pub room_bytes: u64,
        pub usable: bool,
        pub recommended: bool,
        /// Why it cannot be used, and its code (shown greyed out).
        pub reason: Option<String>,
        pub code: Option<String>,
        /// alpd's note (a disk not removed safely is repaired first).
        pub note: Option<String>,
    }

    impl Place {
        /// The small-disk warning applies.
        pub fn small(&self) -> bool {
            // Not known (0) is not small.
            (1..super::SMALL_DISK_BYTES).contains(&self.size_bytes)
        }
    }

    pub fn list(v: &Value) -> Vec<Place> {
        let s = |x: &Value| x.as_str().filter(|t| !t.is_empty()).map(str::to_string);
        v["candidates"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|c| {
                        let size = c["size_bytes"].as_u64().unwrap_or(0);
                        let line = [
                            s(&c["disk_model"]),
                            (size > 0).then(|| super::home::size(size)),
                            s(&c["fs"]).map(|f| f.to_uppercase()),
                        ]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" · ");
                        let free = c["free_bytes"].as_u64().unwrap_or(0);
                        Some(Place {
                            partuuid: s(&c["partuuid"])?,
                            disk: s(&c["disk"]).unwrap_or_default(),
                            title: s(&c["label"]).or_else(|| s(&c["name"])).unwrap_or_default(),
                            line,
                            size_bytes: size,
                            free_bytes: free,
                            room_bytes: c["max_size_bytes"]
                                .as_u64()
                                .filter(|m| *m > 0)
                                .unwrap_or(free),
                            usable: c["usable"].as_bool().unwrap_or(false),
                            recommended: c["recommended"].as_bool().unwrap_or(false),
                            reason: s(&c["reason"]),
                            code: s(&c["code"]),
                            note: s(&c["note"]),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A disk the person may erase and use whole (alpd's `install/disks`
    /// says it can hold data): the folder choice on it turns into this
    /// when encryption is chosen, and a disk without a usable folder is
    /// offered only this way.
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Erasable {
        /// Kernel name, as `install/plan` takes it.
        pub disk: String,
        /// What is on it now (empty: blank).
        pub contents: Vec<String>,
        /// Model and exact size as the list showed them: the fresh plan
        /// must name the same disk ([`super::install::plan_erases`]).
        pub model: String,
        pub size_bytes: u64,
    }

    impl Erasable {
        pub fn holds_files(&self) -> bool {
            !self.contents.is_empty()
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RowKind {
        /// A folder on the disk's own file system: nothing is erased.
        Folder,
        /// The whole disk, erased and prepared.
        Erase,
        /// Cannot be used: greyed with its reason.
        Blocked,
    }

    /// One line of the single disk list of the first setup.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Row {
        pub kind: RowKind,
        pub disk: String,
        /// `Folder`: the place the folder goes on.
        pub place: Option<Place>,
        /// The disk as `install/disks` shows it (`None`: the list could
        /// not be read).
        pub info: Option<super::install::Disk>,
        /// `Folder`: this disk could be erased instead (encryption).
        /// `Erase`: this disk.
        pub erasable: Option<Erasable>,
        /// `Blocked`: translation key and English text of the reason (the
        /// disk list's), else alpd's words for the place.
        pub reason: Option<(String, String)>,
        pub code: Option<String>,
        pub recommended: bool,
    }

    /// The single list of the first setup: every disk that can hold the
    /// archive (a folder on a usable place; USB and internal disks without
    /// another system; never the start stick), then the disks that cannot,
    /// one greyed row each with one reason. `places` is alpd's
    /// `archive/candidates` (partitions), `disks` its `install/disks`
    /// (whole disks, empty when that could not be read).
    pub fn rows(places: &[Place], disks: &[super::install::Disk]) -> Vec<Row> {
        let find = |name: &str| disks.iter().find(|d| d.name == name);
        // The Live way never erases a disk inside the computer (owner
        // 2026-12-17; the installer refuses it too): a folder on it is
        // fine, the whole disk only in scenario C, on the cards.
        let inside = |d: &super::install::Disk| d.internal == Some(true);
        let erasable = |name: &str| {
            find(name)
                .filter(|d| d.can_be_data && !inside(d))
                .map(|d| Erasable {
                    disk: d.name.clone(),
                    contents: d.contents.clone(),
                    model: d.model.clone(),
                    size_bytes: d.size_bytes,
                })
        };
        let mut out: Vec<Row> = Vec::new();
        let has_row = |out: &[Row], name: &str| out.iter().any(|r| r.disk == name);
        for p in places.iter().filter(|p| p.usable) {
            out.push(Row {
                kind: RowKind::Folder,
                disk: p.disk.clone(),
                place: Some(p.clone()),
                info: find(&p.disk).cloned(),
                erasable: erasable(&p.disk),
                reason: None,
                code: None,
                recommended: p.recommended,
            });
        }
        for d in disks.iter().filter(|d| d.can_be_data && !inside(d)) {
            if !has_row(&out, &d.name) {
                out.push(Row {
                    kind: RowKind::Erase,
                    disk: d.name.clone(),
                    place: None,
                    info: Some(d.clone()),
                    erasable: erasable(&d.name),
                    reason: None,
                    code: None,
                    recommended: false,
                });
            }
        }
        // The start stick is never offered, not even greyed.
        let stick =
            |d: &super::install::Disk| d.reason.as_ref().is_some_and(|(k, _)| k == "boot_stick");
        for d in disks
            .iter()
            .filter(|d| (!d.can_be_data || inside(d)) && !stick(d))
        {
            if has_row(&out, &d.name) {
                continue;
            }
            if d.can_be_data {
                out.push(Row {
                    kind: RowKind::Blocked,
                    disk: d.name.clone(),
                    place: None,
                    info: Some(d.clone()),
                    erasable: None,
                    reason: Some((
                        "live_internal".into(),
                        "Not used when you run from the USB stick. To keep your ALP-Archive inside this computer, go back and choose that way.".into(),
                    )),
                    code: None,
                    recommended: false,
                });
                continue;
            }
            // The disk list's reason, else the first one alpd gave for one
            // of its places.
            let first = places.iter().find(|p| p.disk == d.name && !p.usable);
            let reason = d
                .reason
                .clone()
                .filter(|(k, t)| !k.is_empty() || !t.is_empty())
                .or_else(|| {
                    first
                        .and_then(|p| p.reason.clone())
                        .map(|t| (String::new(), t))
                });
            out.push(Row {
                kind: RowKind::Blocked,
                disk: d.name.clone(),
                place: None,
                info: Some(d.clone()),
                erasable: None,
                reason,
                code: first.and_then(|p| p.code.clone()),
                recommended: false,
            });
        }
        // Places of a disk the list does not know (it could not be read):
        // shown as alpd gave them, one greyed row per place.
        for p in places
            .iter()
            .filter(|p| !p.usable && find(&p.disk).is_none())
        {
            out.push(Row {
                kind: RowKind::Blocked,
                disk: p.disk.clone(),
                place: Some(p.clone()),
                info: None,
                erasable: None,
                reason: p.reason.clone().map(|t| (String::new(), t)),
                code: p.code.clone(),
                recommended: false,
            });
        }
        out
    }

    /// The free room as fine as it is shown: not every byte written is a
    /// change of the list.
    fn as_shown(mut p: Place) -> Place {
        p.free_bytes /= 100_000_000;
        p
    }

    /// What changed between two row lists (redraw only when this differs).
    pub fn rows_signature(rows: &[Row]) -> String {
        rows.iter()
            .map(|r| {
                let mut r = r.clone();
                r.place = r.place.map(as_shown);
                format!("{r:?}")
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    /// The first setup's "Keep a second copy on another disk" (owner,
    /// 0.2.93: back in setup, off by default): the disk picked in the list
    /// and a second one are both erased and prepared, and every photo is
    /// kept on both (alpd makes a Btrfs mirror, raid1, of the two
    /// encrypted disks when `install/plan` gets two data disks).
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct SecondCopy {
        /// The switch.
        pub on: bool,
        /// Kernel name of the second disk (`None`: not picked yet).
        pub disk: Option<String>,
    }

    /// Whether the second copy can be switched on.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum CopyOffer {
        /// Yes: the second disk is one of these rows (indexes into the
        /// list, one row per disk, never the disk picked first).
        Ready(Vec<usize>),
        /// Fewer than two disks in the list can be erased whole.
        TooFew,
        /// The disk picked in the list cannot be erased (a folder only).
        FirstCannot,
    }

    /// One row per disk that can be erased whole, in list order: its
    /// whole-disk row, else its first folder row.
    pub fn erasable_disks(rows: &[Row]) -> Vec<usize> {
        let mut seen: Vec<&str> = Vec::new();
        let mut out = Vec::new();
        // Whole-disk rows come after the folder rows; either stands for
        // the disk, the first one wins.
        for (i, r) in rows.iter().enumerate() {
            if r.kind != RowKind::Blocked
                && r.erasable.is_some()
                && !seen.contains(&r.disk.as_str())
            {
                seen.push(&r.disk);
                out.push(i);
            }
        }
        out
    }

    /// What the second copy can do with `first` (the row picked in the
    /// list) as the first disk.
    pub fn copy_offer(rows: &[Row], first: Option<usize>) -> CopyOffer {
        let all = erasable_disks(rows);
        if all.len() < 2 {
            return CopyOffer::TooFew;
        }
        let Some(f) = first.and_then(|i| rows.get(i)) else {
            return CopyOffer::FirstCannot;
        };
        if f.kind == RowKind::Blocked || f.erasable.is_none() {
            return CopyOffer::FirstCannot;
        }
        CopyOffer::Ready(
            all.into_iter()
                .filter(|&i| rows[i].disk != f.disk)
                .collect(),
        )
    }

    impl SecondCopy {
        /// The answer made to fit the list as it is now: off when it
        /// cannot be used; a second disk no longer offered (unplugged, or
        /// now picked first) is dropped, never replaced by another (the
        /// person picks again).
        pub fn fit(&self, rows: &[Row], first: Option<usize>) -> SecondCopy {
            let CopyOffer::Ready(others) = copy_offer(rows, first) else {
                return SecondCopy::default();
            };
            let offered = |d: &str| others.iter().any(|&i| rows[i].disk == d);
            SecondCopy {
                on: self.on,
                disk: self.disk.clone().filter(|d| offered(d)),
            }
        }

        /// The switch turned on: when no second disk was chosen yet and
        /// only one is offered, that one is picked.
        pub fn switched_on(&self, rows: &[Row], first: Option<usize>) -> SecondCopy {
            let mut c = SecondCopy {
                on: true,
                disk: self.disk.clone(),
            }
            .fit(rows, first);
            if c.on
                && c.disk.is_none()
                && let CopyOffer::Ready(o) = copy_offer(rows, first)
                && o.len() == 1
            {
                c.disk = Some(rows[o[0]].disk.clone());
            }
            c
        }
    }

    /// With the second copy on and its disk picked: the two disks erased
    /// (the one picked in the list first). `None` otherwise.
    pub fn mirror_pair(
        rows: &[Row],
        first: Option<usize>,
        copy: &SecondCopy,
    ) -> Option<(Erasable, Erasable)> {
        let copy = copy.fit(rows, first);
        let a = rows.get(first?)?.erasable.clone()?;
        let d = copy.disk.filter(|_| copy.on)?;
        let b = rows
            .iter()
            .find(|r| r.disk == d && r.kind != RowKind::Blocked)?
            .erasable
            .clone()?;
        Some((a, b))
    }

    /// What changed between two lists (the page asks every few seconds and
    /// redraws only when this differs).
    pub fn signature(l: &[Place]) -> String {
        l.iter()
            .map(|p| format!("{:?}", as_shown(p.clone())))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// ALP-OS Live Portable (0.3, owner 2026-12-14: Portable never
    /// deletes): only folders, never a whole disk, and no folder can turn
    /// into an erased disk (no encryption, no second copy). Greyed rows
    /// stay, with their reason.
    pub fn portable_only(rows: Vec<Row>) -> Vec<Row> {
        rows.into_iter()
            .filter(|r| r.kind != RowKind::Erase)
            .map(|mut r| {
                r.erasable = None;
                r
            })
            .collect()
    }

    /// The skipped list with `where` added (alpd's `setup/progress` takes
    /// the whole list).
    pub fn skip_where(skipped: &[String]) -> Vec<String> {
        let mut v = skipped.to_vec();
        if !v.iter().any(|s| s == "where") {
            v.push("where".into());
        }
        v
    }
}

/// The home screen's tiles (owner's 0.2.7 note 6: spread out, an uneven
/// grid). Same facts and wire fields as the web console's home tiles.
pub mod home {
    use serde_json::Value;

    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Tiles {
        /// The archive is open and holds something (else no tiles).
        pub show: bool,
        pub photos: u64,
        pub free_bytes: u64,
        /// `ok`, `low` or `full`.
        pub space: String,
        pub phones: u64,
        /// The connected phones' names (`phone.devices[].name`), as the
        /// owner named them; empty names are left out.
        pub device_names: Vec<String>,
        /// Paired phones that must be paired again (their certificate ends
        /// soon or has ended), by name.
        pub pair_again: Vec<String>,
        /// The last upload, as alpd sent it (RFC 3339).
        pub last_upload: Option<String>,
        /// The photo service cannot say yet how many photos and phones there
        /// are: never shown as none (QA U04).
        pub checking: bool,
        /// `ok`, `warn` or `bad`.
        pub health: String,
        /// Where the archive is kept (disk label or name).
        pub place: Option<String>,
        /// How the archive is protected: `none`, `console`, `password` or
        /// `strong` (`lock.protection`; unknown in a very old alpd).
        pub protection: Option<String>,
        /// The archive's files are not encrypted (open padlock on Home),
        /// whatever the password: [`super::setup::locked_files`] is false.
        pub open_files: bool,
        /// The computer's hottest sensor in °C, when alpd measures it
        /// (`system.temperature_c`).
        pub temperature_c: Option<i64>,
        /// What the owner hid from the lock screen (`console.hidden`:
        /// phones, network, space, backup).
        pub hidden: Vec<String>,
        /// The archive waits for the ALP-OS Password (`archive.state`
        /// `locked`, an encrypted archive after a restart; ADR 0038).
        pub archive_locked: bool,
    }

    impl Tiles {
        /// `ok`, `low`, `full`, or `unknown` when alpd says `ok` but no room
        /// figure exists (0 bytes): the screen must not show a green "all
        /// good" for numbers it does not have (review U4).
        pub fn space_state(&self) -> &str {
            if self.space == "ok" && self.free_bytes == 0 {
                "unknown"
            } else {
                &self.space
            }
        }

        pub fn from_state(w: &Value) -> Self {
            let ar = &w["archive"];
            let ph = &w["phone"];
            let state = ar["state"].as_str().unwrap_or("none");
            let space = ar["space"].as_str().unwrap_or("ok").to_string();
            let index_space = w["index"]["space"].as_str().unwrap_or("ok");
            let health = match ar["health"].as_str() {
                Some(h) => h.to_string(),
                None if state != "open"
                    || space == "full"
                    || index_space == "full"
                    || w["immich"]["state"].as_str() == Some("failed") =>
                {
                    "bad".into()
                }
                None if space == "low" || index_space == "low" => "warn".into(),
                None => "ok".into(),
            };
            let place = &ar["place"];
            Tiles {
                open_files: !super::setup::locked_files(w),
                archive_locked: state == "locked" && super::setup::needs_password(w),
                show: !matches!(
                    state,
                    "none" | "failed" | "creating" | "missing" | "opening"
                ),
                photos: ph["photos"].as_u64().unwrap_or(0),
                free_bytes: ar["free_bytes"].as_u64().unwrap_or(0),
                space,
                phones: ph["phones"].as_u64().unwrap_or(0),
                device_names: ph["devices"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|d| d["name"].as_str())
                            .map(str::trim)
                            .filter(|n| !n.is_empty())
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
                pair_again: w["pairing"]["devices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|d| d["pair_again"].is_string())
                    .map(|d| d["name"].as_str().unwrap_or_default().to_string())
                    .collect(),
                last_upload: ph["last_upload"].as_str().map(str::to_string),
                checking: state == "open"
                    && ph.get("photos").is_some_and(Value::is_null)
                    && matches!(w["immich"]["state"].as_str(), Some("starting" | "ready")),
                health,
                place: place["label"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| place["name"].as_str())
                    .map(str::to_string),
                protection: w["lock"]["protection"].as_str().map(str::to_string),
                temperature_c: w["system"]["temperature_c"]
                    .as_f64()
                    .filter(|t| (-40.0..=150.0).contains(t))
                    .map(|t| t.round() as i64),
                hidden: w["console"]["hidden"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
            }
        }
    }

    /// The phone names for the Phones tile: the first `max`, then `+N`
    /// for the rest (a tile is narrow).
    pub fn names_line(names: &[String], max: usize) -> String {
        let mut line = names
            .iter()
            .take(max)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if names.len() > max {
            line.push_str(&format!(" +{}", names.len() - max));
        }
        line
    }

    /// How full a disk is, in whole percent, the same on every screen. 100
    /// only when nothing is left, 0 only when nothing is used.
    pub fn percent(used: u64, size: u64) -> u8 {
        if size == 0 {
            return 0;
        }
        let used = u128::from(used.min(size));
        let size = u128::from(size);
        let near = ((used * 200 + size) / (size * 2)) as u8;
        match used {
            0 => 0,
            u if u == size => 100,
            _ => near.clamp(1, 99),
        }
    }

    /// `12,345` (English digit groups; translation comes after beta).
    pub fn number(n: u64) -> String {
        let s = n.to_string();
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(c);
        }
        out
    }

    /// `850 GB`, `12.5 TB` (decimal units, as the web console).
    pub fn size(b: u64) -> String {
        if b >= 1_000_000_000_000 {
            let tb = format!("{:.1}", b as f64 / 1e12);
            format!("{} TB", tb.strip_suffix(".0").unwrap_or(&tb))
        } else {
            format!("{} GB", (b as f64 / 1e9).round() as u64)
        }
    }

    /// About how many photos fit in `b` bytes (4.3 MB a photo, rounded to
    /// thousands), as the web console says it.
    pub fn room_photos(b: u64) -> String {
        let n = b as f64 / 4.3e6;
        // Rounded to thousands, but never down to "0" for a disk that
        // still has some room: hundreds, then tens for a nearly full one.
        let step = if n >= 5000.0 {
            1000.0
        } else if n >= 500.0 {
            100.0
        } else {
            10.0
        };
        number(((n / step).round() * step) as u64)
    }
}

/// The gallery view (ADR 0028: Immich in a locked embedded viewer).
pub mod gallery {
    use serde_json::Value;

    /// The only origin the gallery view may show: the gallery proxy on
    /// loopback (nginx 127.0.0.1:8412, its own origin, never the console's).
    pub const ORIGIN: &str = "http://127.0.0.1:8412";

    /// `immich.gallery_url` when alpd says the gallery is ready and it is
    /// the gallery proxy; anything else is ignored.
    pub fn url(w: &Value) -> Option<String> {
        w["immich"]["gallery_url"]
            .as_str()
            .filter(|u| allowed(u))
            .map(str::to_string)
    }

    /// What happens when a gallery that was waited for can be opened.
    #[derive(Debug, PartialEq, Eq)]
    pub enum Arrived {
        Open,
        Tell,
    }

    /// Owner 2026-12-30: it opens by itself only for someone on Home; anyone
    /// elsewhere gets a message. The Photos waiting page (`gallery`) opens
    /// it anyway.
    pub fn arrived(awaited: bool, page: Option<&str>, in_setup: bool) -> Option<Arrived> {
        if !awaited || page == Some("gallery") {
            return None;
        }
        Some(if page == Some("home") && !in_setup {
            Arrived::Open
        } else {
            Arrived::Tell
        })
    }

    /// Why there is no gallery yet: a text key of ours, or alpd's words.
    #[derive(Debug, PartialEq, Eq)]
    pub enum Why {
        Key(&'static str),
        Words(String),
    }

    /// No archive open yet, the old gallery waiting for an answer, else
    /// alpd's words (`immich.detail`, else `immich.error.message`), else
    /// "starting" (review 0.2.88: never spin on "starting" for ever).
    pub fn why_not(w: &Value) -> Why {
        let i = &w["immich"];
        if w["archive"]["state"].as_str().is_some_and(|s| s != "open") {
            return Why::Key("home.gallery.noarchive");
        }
        if i["restore_ask"].as_bool() == Some(true) {
            return Why::Key("home.gallery.restore");
        }
        [i["detail"].as_str(), i["error"]["message"].as_str()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|s| !s.is_empty())
            .map_or(Why::Key("home.gallery.starting"), |s| {
                Why::Words(s.to_string())
            })
    }

    /// May the view load `uri`? Only pages of [`ORIGIN`] (no other host,
    /// port, scheme or user part); `about:blank` for an empty frame.
    pub fn allowed(uri: &str) -> bool {
        if uri == "about:blank" {
            return true;
        }
        uri.strip_prefix(ORIGIN)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }
}

/// Phone pairing on this screen (ADR 0017): the QR the ALPArchive app scans
/// and the approval of a phone that scanned it.
pub mod pairing {
    use serde_json::Value;

    /// A phone waiting for approval (`state.pairing.pending`).
    #[derive(Debug, Clone, PartialEq)]
    pub struct Pending {
        pub id: String,
        /// The phone's name, else its model, else empty.
        pub name: String,
        /// The code the phone shows too.
        pub code: String,
        /// This phone was paired before: approving replaces its old entry
        /// (`again`, ADR 0033 §16).
        pub again: bool,
    }

    pub fn pending(w: &Value) -> Vec<Pending> {
        w["pairing"]["pending"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| {
                        let s = |k: &str| p[k].as_str().unwrap_or_default().trim().to_string();
                        let (id, code) = (s("id"), s("code"));
                        if id.is_empty() || code.is_empty() {
                            return None;
                        }
                        let name = Some(s("name"))
                            .filter(|n| !n.is_empty())
                            .unwrap_or_else(|| s("model"));
                        let again = p["again"].as_bool().unwrap_or(false);
                        Some(Pending {
                            id,
                            name,
                            code,
                            again,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Why no pairing code can be shown yet (`state.pairing.wait`): the
    /// error's key and alpd's words. `None`: pairing may start.
    pub fn wait(w: &Value) -> Option<(String, String)> {
        let e = &w["pairing"]["wait"];
        let key = e["key"].as_str()?.to_string();
        Some((key, e["message"].as_str().unwrap_or_default().to_string()))
    }

    /// `pair/open` refused only for now: the page asks again by itself.
    pub fn waits(key: &str) -> bool {
        matches!(
            key,
            "pair.gallery_ask"
                | "pair.gallery_starting"
                | "pair.gallery_stopped"
                | "pair.password_late"
        )
    }

    /// The QR modules of `text` (row by row, `true` = dark) and the side
    /// length, without the quiet zone. Same encoder and error correction
    /// as alpd's SVG (`alp_live::qr`).
    pub fn qr(text: &str) -> Option<(usize, Vec<bool>)> {
        use qrcodegen::{QrCode, QrCodeEcc};
        let q = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
        let n = q.size();
        let cells = (0..n)
            .flat_map(|y| (0..n).map(move |x| (x, y)))
            .map(|(x, y)| q.get_module(x, y))
            .collect();
        Some((usize::try_from(n).ok()?, cells))
    }

    /// "m:ss" for the time left.
    pub fn left(seconds: u64) -> (String, String) {
        ((seconds / 60).to_string(), format!("{:02}", seconds % 60))
    }

    /// The status line on the phone step (`POST phone/pair`): its kind
    /// ("ok", "warn", "bad") and its catalog key, or alpd's own reason
    /// (empty key) when it gave one. Shown always, so the person sees the
    /// gallery go from starting to ready while setting up the app.
    pub fn chip(pair: &Value) -> (&'static str, &'static str) {
        if pair["ready"].as_bool().unwrap_or(false) {
            return ("ok", "phone.chip.ready");
        }
        let has_reason = pair["immich"]["reason"]
            .as_str()
            .is_some_and(|r| !r.is_empty());
        match pair["immich"]["state"].as_str().unwrap_or_default() {
            "failed" if has_reason => ("bad", ""),
            "failed" => ("bad", "phone.gallery_failed"),
            "paused" | "off" => ("bad", ""),
            _ if has_reason => ("warn", ""),
            "starting" => ("warn", "phone.gallery_starting"),
            _ => ("warn", "phone.preparing"),
        }
    }

    /// One line of "Check connection" (`GET phone/connection`): good or
    /// not, its catalog key, and the address it names (if any). Same
    /// lines as the web console's check.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Line {
        pub ok: bool,
        pub key: &'static str,
        pub arg: String,
    }

    pub fn connection_lines(c: &Value) -> Vec<Line> {
        let addrs: Vec<&str> = c["addresses"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let line = |ok, key, arg: &str| Line {
            ok,
            key,
            arg: arg.to_string(),
        };
        let mut out = vec![if addrs.is_empty() {
            line(false, "conn.addr.none", "")
        } else {
            line(true, "conn.addr", &addrs.join(", "))
        }];
        let web = c["nginx_active"].as_bool().unwrap_or(false);
        out.push(line(
            web,
            if web {
                "conn.server"
            } else {
                "conn.server.off"
            },
            "",
        ));
        for x in c["served"].as_array().into_iter().flatten() {
            let a = x["address"].as_str().unwrap_or_default();
            let key = match (x["ok"].as_bool(), x["answers"].as_bool()) {
                (Some(true), _) => "conn.cert",
                (_, Some(false)) => "conn.cert.silent",
                _ => "conn.cert.bad",
            };
            out.push(line(key == "conn.cert", key, a));
        }
        if c["only_paired_phones"] == serde_json::json!(true) {
            out.push(line(true, "conn.strict", ""));
        }
        out
    }
}

/// The top bar (the 0.2.7 console's system bar, T18/T57): network and
/// the address phones use, the backup disk, battery, overall status.
pub mod bar {
    use super::Level;
    use serde_json::Value;

    /// A status colour; the bar never shows colour without an icon and a
    /// spoken label (accessibility).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Tone {
        Ok,
        Warn,
        Bad,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub enum Net {
        Off,
        /// A cable is in, the router has not answered yet.
        Waiting,
        Cable,
        /// Network name and signal 0..=4 when known.
        Wifi(String, Option<u8>),
    }

    #[derive(Debug, Clone, PartialEq)]
    pub struct Bar {
        pub net: Net,
        /// The first address (the one phones use, alpd lists it first).
        pub ip: Option<String>,
        /// Percent and whether it is plugged in.
        pub battery: Option<(u8, bool)>,
        /// Text key of the disk's state and its tone; `None` while the
        /// archive is locked (nothing is known yet).
        pub disk: Option<(&'static str, Tone)>,
        /// Free archive bytes (for `tray.disk.ok`).
        pub free_bytes: u64,
        pub level: Level,
        /// "alpha 0.2.8" from the release name.
        pub version: Option<String>,
        /// The status window is on (demo 0.36): the bar has no bell then.
        pub status_window: bool,
    }

    impl Bar {
        pub fn from_state(w: &Value) -> Self {
            let nw = &w["network"];
            let ports = nw["ports"].as_array().cloned().unwrap_or_default();
            let port = |kind: &str| {
                ports
                    .iter()
                    .find(|p| p["kind"] == kind && p["state"] == "connected")
            };
            let online = nw["online"].as_bool().unwrap_or(false);
            let net = if !online {
                if ports.iter().any(|p| p["state"] == "waiting") {
                    Net::Waiting
                } else {
                    Net::Off
                }
            } else if port("wired").is_none()
                && let Some(p) = port("wifi")
            {
                Net::Wifi(
                    p["ssid"].as_str().unwrap_or_default().to_string(),
                    p["signal"].as_u64().map(|s| s.min(4) as u8),
                )
            } else {
                Net::Cable
            };
            let ip = nw["addresses"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(|a| a.as_str().or(a["address"].as_str()))
                .or(nw["address"].as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let b = &w["system"]["battery"];
            let battery = b["percent"].as_f64().map(|p| {
                (
                    p.round().clamp(0.0, 100.0) as u8,
                    b["charging"].as_bool().unwrap_or(false),
                )
            });
            let ar = &w["archive"];
            let space = |v: &Value| v["space"].as_str().unwrap_or("ok").to_string();
            let (sa, si) = (space(ar), space(&w["index"]));
            let health = ar["health"].as_str().unwrap_or("ok");
            let disk = match ar["state"].as_str().unwrap_or("") {
                "open" if sa == "full" || si == "full" => Some(("tray.disk.full", Tone::Bad)),
                "open" if health == "bad" => Some(("tray.disk.bad", Tone::Bad)),
                "open" if sa == "low" || si == "low" || health == "warn" => {
                    Some(("tray.disk.low", Tone::Warn))
                }
                "open" => Some(("tray.disk.ok", Tone::Ok)),
                "missing" => Some(("tray.disk.missing", Tone::Bad)),
                // Only a password opens it; an unprotected stick's index
                // opens by itself at start ("nothing known yet").
                "locked" if super::setup::needs_password(w) => {
                    Some(("tray.disk.locked", Tone::Warn))
                }
                "creating" => Some(("tray.disk.creating", Tone::Warn)),
                // Being opened after the sign-in: not a problem.
                "opening" => Some(("tray.disk.opening", Tone::Ok)),
                "none" | "failed" => Some(("tray.disk.none", Tone::Warn)),
                _ => None,
            };
            let release = w["system"]["release"].as_str().unwrap_or_default();
            Bar {
                net,
                ip,
                battery,
                disk,
                free_bytes: ar["free_bytes"].as_u64().unwrap_or(0),
                level: Level::from_wire(w["status"]["level"].as_str().unwrap_or("ok")),
                version: version_tag(release),
                status_window: crate::status_view::Placement::from_state(w).on,
            }
        }
    }

    /// "alpha 0.2.8" out of "ALP-OS alpha 0.2.8 (installed)"; `None` for a
    /// release without alpha/beta (a stable one needs no tag).
    pub fn version_tag(release: &str) -> Option<String> {
        let words: Vec<&str> = release.split_whitespace().collect();
        words.windows(2).find_map(|p| {
            let kind = p[0].to_ascii_lowercase();
            let num = p[1].trim_end_matches(|c: char| !c.is_ascii_digit());
            ((kind == "alpha" || kind == "beta")
                && !num.is_empty()
                && num.chars().all(|c| c.is_ascii_digit() || c == '.'))
            .then(|| format!("{kind} {num}"))
        })
    }

    impl Tone {
        /// The bar's tone for an overall level.
        pub fn of(level: Level) -> Self {
            match level {
                Level::Ok | Level::Note => Tone::Ok,
                Level::Action => Tone::Warn,
                Level::Now | Level::Critical => Tone::Bad,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_phone_step_says_how_far_the_gallery_is() {
        use super::pairing::chip;
        use serde_json::json;
        assert_eq!(chip(&json!({"ready": true})), ("ok", "phone.chip.ready"));
        assert_eq!(
            chip(&json!({"ready": false, "immich": {"state": "starting"}})),
            ("warn", "phone.gallery_starting")
        );
        assert_eq!(
            chip(
                &json!({"ready": false, "immich": {"state": "ready", "reason": "Getting the phone password ready."}})
            ),
            ("warn", "")
        );
        assert_eq!(
            chip(&json!({"ready": false, "immich": {"state": "failed"}})),
            ("bad", "phone.gallery_failed")
        );
        assert_eq!(
            chip(
                &json!({"ready": false, "immich": {"state": "off", "reason": "Set up the archive first."}})
            ),
            ("bad", "")
        );
    }

    #[test]
    fn check_connection_lists_address_server_and_certificate() {
        use super::pairing::connection_lines;
        use serde_json::json;
        let l = connection_lines(&json!({
            "addresses": ["192.168.1.5"], "nginx_active": true,
            "served": [{"address": "192.168.1.5", "ok": false, "answers": false}],
            "only_paired_phones": false,
        }));
        let keys: Vec<_> = l.iter().map(|x| (x.ok, x.key)).collect();
        assert_eq!(
            keys,
            [
                (true, "conn.addr"),
                (true, "conn.server"),
                (false, "conn.cert.silent")
            ]
        );
        assert_eq!(l[0].arg, "192.168.1.5");
        let l = connection_lines(&json!({}));
        assert_eq!(l[0].key, "conn.addr.none");
        assert!(!l[1].ok);
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn encrypting_always_passes_pay_attention() {
        use super::setup::{LockView::*, lock_back, lock_next};
        // Keeping the files unlocked: the answer at once.
        assert_eq!(lock_next(Choose, false), None);
        // Encrypting: first what opens the archive, then the answer.
        assert_eq!(lock_next(Choose, true), Some(Attention));
        assert_eq!(lock_next(Attention, true), None);
        assert_eq!(lock_back(Attention), Some(Choose));
        assert_eq!(lock_back(Choose), None);
    }

    #[test]
    fn the_open_padlock_follows_encryption_not_the_password() {
        let open = home::Tiles::from_state(&json!({"archive": {"state": "open",
            "encrypted": false}, "lock": {"protection": "password"}}));
        assert!(open.open_files);
        let locked = home::Tiles::from_state(&json!({"archive": {"state": "open",
            "encrypted": true}, "lock": {"protection": "password"}}));
        assert!(!locked.open_files);
    }

    #[test]
    fn space_unknown_is_never_green() {
        let mut t = home::Tiles {
            space: "ok".into(),
            ..Default::default()
        };
        assert_eq!(t.space_state(), "unknown");
        t.free_bytes = 5_000_000_000;
        assert_eq!(t.space_state(), "ok");
        t.space = "low".into();
        t.free_bytes = 0;
        assert_eq!(t.space_state(), "low");
    }

    #[test]
    fn disk_contents_in_plain_words() {
        use install::plain_contents as p;
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(p(&[]), ("empty", None));
        assert_eq!(
            p(&v(&["vfat (100 MB)", "ntfs \"Windows\" (511 GB)"])),
            ("windows", None)
        );
        assert_eq!(
            p(&v(&["vfat \"PHOTOS\" (6 GB)"])),
            ("files", Some("PHOTOS".into()))
        );
        assert_eq!(p(&v(&["ext4 \"backup\" (20 TB)"])).0, "linux");
        assert_eq!(p(&v(&["apfs (1 TB)"])).0, "mac");
        assert_eq!(p(&v(&["an unfinished ALP-OS install"])).0, "alp_install");
        assert_eq!(p(&v(&["unknown contents (2 TB)"])), ("files", None));
    }

    #[test]
    fn bar_reads_network_disk_battery_and_version() {
        let w = json!({
            "network": {"online": true, "ports": [
                {"kind": "wifi", "state": "connected", "ssid": "Home", "signal": 3}],
                "addresses": [{"address": "192.168.1.23", "kind": "wifi"}, "10.0.0.2"]},
            "system": {"battery": {"percent": 75.6, "charging": true},
                       "release": "ALP-OS alpha 0.2.8"},
            "archive": {"state": "open", "space": "low", "free_bytes": 5},
            "status": {"level": "action"}
        });
        let b = bar::Bar::from_state(&w);
        assert_eq!(b.net, bar::Net::Wifi("Home".into(), Some(3)));
        assert_eq!(b.ip.as_deref(), Some("192.168.1.23"));
        assert_eq!(b.battery, Some((76, true)));
        assert_eq!(b.disk, Some(("tray.disk.low", bar::Tone::Warn)));
        assert_eq!(b.level, Level::Action);
        assert_eq!(b.version.as_deref(), Some("alpha 0.2.8"));

        let off = bar::Bar::from_state(&json!({
            "network": {"online": false, "ports": [{"kind": "wired", "state": "waiting"}]},
            "archive": {"state": "locked"}, "lock": {"protection": "password"}
        }));
        assert_eq!(off.net, bar::Net::Waiting);
        assert_eq!(off.ip, None);
        assert_eq!(off.battery, None);
        // Owner report 0.2.89: a locked archive says what opens it, not
        // nothing.
        assert_eq!(off.disk, Some(("tray.disk.locked", bar::Tone::Warn)));
        let t = home::Tiles::from_state(
            &json!({"archive": {"state": "locked"}, "lock": {"protection": "strong"}}),
        );
        assert!(t.archive_locked);
        // An unprotected stick has no password to ask for.
        for p in [json!("none"), json!("console"), json!(null)] {
            let w = json!({"archive": {"state": "locked"}, "lock": {"protection": p}});
            assert!(!home::Tiles::from_state(&w).archive_locked, "{p}");
            assert_eq!(bar::Bar::from_state(&w).disk, None, "{p}");
        }
        assert!(!home::Tiles::from_state(&json!({"archive": {"state": "open"}})).archive_locked);
        let cable = bar::Bar::from_state(&json!({
            "network": {"online": true, "address": "10.1.1.1", "ports": [
                {"kind": "wired", "state": "connected"},
                {"kind": "wifi", "state": "connected", "ssid": "x"}]},
            "archive": {"state": "open", "health": "bad"}
        }));
        assert_eq!(cable.net, bar::Net::Cable);
        assert_eq!(cable.ip.as_deref(), Some("10.1.1.1"));
        assert_eq!(cable.disk, Some(("tray.disk.bad", bar::Tone::Bad)));
    }

    #[test]
    fn tiles_read_temperature_and_hidden_items() {
        let t = home::Tiles::from_state(&json!({
            "system": {"temperature_c": 54.6},
            "console": {"hidden": ["phones", 3, "space"]}
        }));
        assert_eq!(t.temperature_c, Some(55));
        assert_eq!(t.hidden, ["phones", "space"]);
        let none = home::Tiles::from_state(&json!({"system": {"temperature_c": 999}}));
        assert_eq!(none.temperature_c, None);
        assert!(none.hidden.is_empty());
    }

    #[test]
    fn tiles_list_the_phone_names() {
        let t = home::Tiles::from_state(&json!({
            "phone": {"devices": [
                {"id": "a", "name": "Pixel"},
                {"id": "b", "name": "  "},
                {"id": "c"},
                {"id": "d", "name": "Tablet"},
                {"id": "e", "name": "Work phone"}
            ]}
        }));
        assert_eq!(t.device_names, ["Pixel", "Tablet", "Work phone"]);
        assert_eq!(home::names_line(&t.device_names, 2), "Pixel, Tablet +1");
        assert_eq!(home::names_line(&t.device_names[..1], 2), "Pixel");
        assert_eq!(home::names_line(&[], 2), "");
    }

    #[test]
    fn a_phone_to_pair_again_is_named_on_home_and_in_the_list() {
        let w = json!({"pairing": {"devices": [
            {"serial": "1", "name": "Pixel", "pair_again": "soon"},
            {"serial": "2", "name": "Tablet", "pair_again": null}]}});
        assert_eq!(home::Tiles::from_state(&w).pair_again, ["Pixel"]);
        let p = crate::set::Phones::from_state(&w);
        assert_eq!(p.paired[0].pair_again.as_deref(), Some("soon"));
        assert_eq!(p.paired[1].pair_again, None);
    }

    #[test]
    fn version_tag_only_for_test_releases() {
        assert_eq!(
            bar::version_tag("ALP-OS Live alpha 0.2.7").as_deref(),
            Some("alpha 0.2.7")
        );
        assert_eq!(
            bar::version_tag("ALP-OS Beta 1.0,").as_deref(),
            Some("beta 1.0")
        );
        assert_eq!(bar::version_tag("ALP-OS 1.0"), None);
        assert_eq!(bar::version_tag(""), None);
    }

    #[test]
    fn alerts_worst_first_keeping_order() {
        let w = json!({"alerts": [
            {"level": "note", "key": "a", "message": "A"},
            "junk",
            {"level": "now", "key": "b", "message": "B", "code": "ALP-INST-001"},
            {"level": "note", "key": "c", "message": "C"},
            {"level": "strange", "key": "d"}
        ]});
        let l = alert_list(&w);
        let keys: Vec<&str> = l.iter().map(|a| a.key.as_str()).collect();
        assert_eq!(keys, ["b", "a", "c", "d"]);
        assert_eq!(l[0].code.as_deref(), Some("ALP-INST-001"));
        assert_eq!(l[3].level, Level::Ok);
        assert!(alert_list(&json!({})).is_empty());
    }

    #[test]
    fn settings_from_state() {
        let w = json!({
            "system": {"release": "ALP-OS 0.2.8", "build": "abc 2026-11-24"},
            "clock": {"now": 1_795_000_000u64, "synced": true},
            "update": {"supported": true, "current": "0.2.8", "newer": {"version": "0.2.9", "state": "ready"}},
            "pairing": {"devices": [
                {"serial": "10AB", "name": "Phone", "model": "Pixel"},
                {"serial": "10CD", "name": "Old", "revoked": true},
                {"name": "no serial"}
            ]}
        });
        let s = Settings::from_state(&w);
        assert_eq!(s.release.as_deref(), Some("ALP-OS 0.2.8"));
        assert_eq!(s.clock, Some((1_795_000_000, true)));
        assert_eq!(s.update_newer.as_deref(), Some("0.2.9"));
        assert_eq!(
            s.devices,
            vec![("10AB".into(), "Phone".into(), "Pixel".into())]
        );
        assert_eq!(Settings::from_state(&json!({})), Settings::default());
    }

    #[test]
    fn older_alpd_means_safe_defaults() {
        let s = Screen::from_state(&json!({}));
        assert!(s.open);
        assert_eq!(s.level, Level::Ok);
        assert!(!s.setup_finished);
        assert_eq!(s.home_keys().0, "lock.msg.ok");
    }

    #[test]
    fn reads_lock_and_worst_alert() {
        let s = Screen::from_state(&json!({
            "console": {"state": "locked"},
            "lock": {"state": "locked", "retry_after_seconds": 30},
            "setup": {"finished": true},
            "status": {"level": "action", "message": "Connect the archive disk."},
            "alerts": [{}, {}]
        }));
        assert!(!s.open && s.index_locked);
        assert_eq!(s.sign_in_key(), "unlock.label");
        assert_eq!(Screen::from_state(&json!({})).sign_in_key(), "pw.label");
        assert_eq!(s.wait, 30);
        assert_eq!(s.level, Level::Action);
        assert_eq!(s.message.as_deref(), Some("Connect the archive disk."));
        assert_eq!(s.alerts, 2);
        assert_eq!(s.home_keys().0, "home.title.attn");
    }

    /// Owner report 0.2.93: right after a restart and sign-in the archive
    /// is opened (seconds); the home said "Something needs your attention".
    #[test]
    fn an_unplugged_archive_disk_is_told_everywhere() {
        let of = |a: Value| super::disk_away(&json!({"archive": a}));
        assert!(of(json!({"state": "open", "missing_disks": ["WDC"],
            "error": {"key": "archive.disk_away"}})));
        assert!(of(json!({"state": "open", "missing_disks": [],
            "error": {"key": "archive.disk_away"}})));
        assert!(of(json!({"state": "missing", "missing_disks": ["WDC"]})));
        // A mirror goes on with its other disk, and a damaged one is not away.
        assert!(!of(json!({"state": "open", "missing_disks": ["WDC"],
            "error": {"key": "archive.disk_missing"}})));
        assert!(!of(json!({"state": "missing", "missing_disks": []})));
        assert!(!of(json!({"state": "open", "error": null})));
    }

    #[test]
    fn an_opening_archive_is_no_warning() {
        let w = json!({"archive": {"state": "opening", "error": null}, "status": {"level": "ok"}});
        let s = Screen::from_state(&w);
        assert!(s.opening && !s.level.needs_user());
        assert_eq!(
            s.home_keys(),
            ("home.title.opening", Some("home.sub.opening"))
        );
        // Tiles wait for the open archive (no zeros meanwhile).
        assert!(!home::Tiles::from_state(&w).show);
        // A real problem still wins.
        let bad = json!({"archive": {"state": "opening"}, "status": {"level": "now"}});
        assert_eq!(Screen::from_state(&bad).home_keys().0, "home.title.attn");
        // Not "missing": no "Needs you" and no warning list entry.
        assert!(
            crate::set::needs_you(&w)
                .iter()
                .all(|(k, _, _)| !k.starts_with("needs.disk"))
        );
        assert!(
            crate::set::warnings(&w)
                .iter()
                .all(|(_, k)| *k != "status.bad.archive")
        );
    }

    #[test]
    fn a_note_is_still_all_good() {
        let s = Screen::from_state(&json!({"status": {"level": "note"}}));
        assert!(!s.level.needs_user());
        assert_eq!(s.home_keys().0, "lock.msg.ok");
    }

    /// The 0.3 offers reach the delete wizard unchanged.
    #[test]
    fn install_disk_offers() {
        let d = install::disks(&json!({"disks": [{"name": "nvme0n1", "usable": false,
            "offers": {
                "full_system": {"show": "pick", "caution": "windows", "group": "disks",
                    "actions": [{"do": "delete", "loss": "windows",
                                 "confirm": ["popup", "stop", "last_chance"]}]},
                "full_archive": {"show": "locked", "why": "holds_windows"},
                "restore": {"show": "hidden"}}}]}));
        let a = d[0].actions("full_system");
        assert_eq!(a.len(), 1);
        let w = crate::delete_wizard::Wizard::from_offer(a[0], "nvme0n1").unwrap();
        assert_eq!(w.popup().0, "WINDOWS found on this hard disk");
        assert!(d[0].actions("full_archive").is_empty());
        assert_eq!(d[0].locked_why("full_archive"), Some("holds_windows"));
        assert!(d[0].hidden("restore") && !d[0].hidden("full_system"));
        // An older alpd without offers: nothing to pick from the 0.3 pages.
        let old = install::disks(&json!({"disks": [{"name": "sda", "usable": true}]}));
        assert!(old[0].actions("full_system").is_empty() && old[0].locked_why("x").is_none());
    }

    #[test]
    fn install_disks_and_plan() {
        let w = json!({"disks": [
            {"name": "sda", "model": "Disk", "size": "500 GB", "transport": "sata",
             "usable": true, "roles": ["system_and_data", "system", "data"], "contents": []},
            {"name": "sdb", "size": "1 TB", "usable": true, "roles": ["data"],
             "contents": ["ntfs \"Photos\" (1000 GB)"]},
            {"name": "nvme0n1", "usable": false,
             "reason": {"key": "holds_windows", "text": "Holds Windows."}},
            "junk"
        ]});
        let d = install::disks(&w);
        assert_eq!(d.len(), 3);
        assert!(d[0].can_be_system && d[0].can_be_data && d[0].contents.is_empty());
        assert!(!d[1].can_be_system && d[1].can_be_data);
        assert!(!d[2].usable && !d[2].can_be_data);
        assert_eq!(d[2].reason.as_ref().unwrap().0, "holds_windows");
        assert!(!d[2].reopenable);
        assert_eq!(d[0].kind, "", "sata without alpd's kind: unknown");
        let k = install::disks(&json!({"disks": [
            {"name": "a", "kind": "hdd", "transport": "sata"},
            {"name": "b", "transport": "usb"},
            {"name": "c", "transport": "nvme"},
            {"name": "d", "kind": "floppy", "transport": "usb"}]}));
        let kinds: Vec<&str> = k.iter().map(|d| d.kind.as_str()).collect();
        assert_eq!(kinds, ["hdd", "usb", "ssd", "usb"]);
        // An old archive: not usable, but it can be opened again.
        let old = install::disks(&json!({"disks": [{"name": "sdc", "usable": false,
            "reopenable": true, "reason": {"key": "alp_archive", "text": "An archive."}}]}));
        assert!(old[0].reopenable && !old[0].can_be_data);
        let usable = install::disks(&json!({"disks": [{"name": "sdc", "usable": true,
            "reopenable": true, "roles": ["data"]}]}));
        assert!(!usable[0].reopenable, "only greyed-out disks are reopened");

        let p = install::plan(&json!({
            "erases": [{"name": "sdb", "model": "M", "size": "1 TB", "contents": ["x"]}],
            "strong_warning": true, "pool": {"usable": "1 TB", "protection": "bit_rot_only"}
        }));
        assert!(p.strong_warning);
        assert_eq!(p.erases[0].3, ["x"]);
        assert!(p.reopen.is_empty());
        assert!(!p.archive_later);
        let p = install::plan(&json!({"erases": [], "archive": "choose", "pool": null}));
        assert!(p.archive_later);
        let p = install::plan(&json!({"erases": [], "reopen": ["sdb", "sdc"]}));
        assert_eq!(p.reopen, ["sdb", "sdc"]);
        // A plan without the flag never skips the warning.
        assert!(install::plan(&json!({})).strong_warning);

        let (avail, job) = install::state(&json!({"install": {"available": true,
            "job": {"running": true, "percent": 40, "key": "k", "message": "m", "result": null}}}));
        assert!(avail);
        assert_eq!(job.unwrap().percent, 40);
        assert_eq!(install::state(&json!({})), (false, None));
    }

    #[test]
    fn home_tiles_read_the_wire() {
        use super::home::{Tiles, number, room_photos, size};
        let t = Tiles::from_state(&json!({
            "archive": {"state": "open", "space": "low", "free_bytes": 2_500_000_000_000u64,
                        "place": {"label": "", "name": "sdb"}},
            "phone": {"photos": 1234567, "phones": 2, "last_upload": "2026-11-24T10:00:00Z"}
        }));
        assert!(t.show);
        assert_eq!(
            (t.photos, t.phones, t.health.as_str()),
            (1234567, 2, "warn")
        );
        assert_eq!(t.place.as_deref(), Some("sdb"));
        assert_eq!(number(1234567), "1,234,567");
        assert_eq!(number(999), "999");
        assert_eq!(size(2_500_000_000_000), "2.5 TB");
        assert_eq!(size(3_000_000_000_000), "3 TB");
        assert_eq!(size(850_400_000_000), "850 GB");
        assert_eq!(room_photos(43_000_000_000), "10,000");
        // A nearly full disk never says "0 photos" while some room is left.
        assert_eq!(room_photos(2_100_000_000), "490");
        assert_eq!(room_photos(1_000_000_000), "230");
        let none = Tiles::from_state(&json!({}));
        assert!(!none.show);
        assert_eq!(none.health, "bad");
        let ok = Tiles::from_state(&json!({"archive": {"state": "open", "health": "ok"}}));
        assert_eq!(ok.health, "ok");
    }

    #[test]
    fn the_gallery_view_stays_on_the_gallery_origin() {
        use super::gallery::{allowed, url};
        assert!(allowed("http://127.0.0.1:8412/"));
        assert!(allowed("http://127.0.0.1:8412/photos/abc?x=1"));
        assert!(allowed("http://127.0.0.1:8412"));
        assert!(allowed("about:blank"));
        for bad in [
            "http://127.0.0.1:8411/api/v1/live/state",
            "http://127.0.0.1:84120/",
            "http://127.0.0.1:8412.evil.example/",
            "http://127.0.0.1:8412@evil.example/",
            "https://127.0.0.1:8412/",
            "http://localhost:8412/",
            "https://immich.app/",
            "file:///etc/passwd",
            "javascript:alert(1)",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
        assert_eq!(
            url(&json!({"immich": {"gallery_url": "http://127.0.0.1:8412/"}})).as_deref(),
            Some("http://127.0.0.1:8412/")
        );
        assert_eq!(
            url(&json!({"immich": {"gallery_url": "http://evil/"}})),
            None
        );
        assert_eq!(url(&json!({})), None);
    }

    #[test]
    fn a_waited_for_gallery_opens_only_from_home() {
        use super::gallery::{Arrived, arrived};
        assert_eq!(arrived(true, Some("home"), false), Some(Arrived::Open));
        assert_eq!(arrived(true, Some("files"), false), Some(Arrived::Tell));
        assert_eq!(arrived(true, Some("home"), true), Some(Arrived::Tell));
        assert_eq!(arrived(true, Some("gallery"), false), None);
        assert_eq!(arrived(false, Some("home"), false), None);
    }

    #[test]
    fn why_no_gallery_uses_alpds_words() {
        use super::gallery::{Why, why_not};
        let starting = Why::Key("home.gallery.starting");
        assert_eq!(why_not(&json!({})), starting);
        assert_eq!(why_not(&json!({"immich": {"detail": "  "}})), starting);
        assert_eq!(
            why_not(&json!({"immich": {"detail": "Starting, 40 s"}})),
            Why::Words("Starting, 40 s".into())
        );
        assert_eq!(
            why_not(&json!({"immich": {"detail": null,
                "error": {"key": "immich.failed", "message": "Postgres did not start."}}})),
            Why::Words("Postgres did not start.".into())
        );
        assert_eq!(
            why_not(&json!({"archive": {"state": "none"}, "immich": {"state": "off"}})),
            Why::Key("home.gallery.noarchive")
        );
        assert_eq!(
            why_not(&json!({"archive": {"state": "open"},
                "immich": {"restore_ask": true, "detail": "This backup disk holds a gallery"}})),
            Why::Key("home.gallery.restore")
        );
    }

    #[test]
    fn pairing_reads_pending_phones_and_draws_the_qr() {
        use super::pairing::{left, pending, qr};
        let p = pending(&json!({"pairing": {"pending": [
            {"id": "r1", "name": "", "model": "Pixel 8", "code": "123 456"},
            {"id": "r2", "name": "Dana's phone", "code": "999 000", "again": true},
            {"id": "", "code": "1"},
            {"id": "r3"}
        ]}}));
        assert_eq!(p.len(), 2);
        assert_eq!(
            (p[0].name.as_str(), p[0].code.as_str()),
            ("Pixel 8", "123 456")
        );
        assert_eq!(p[1].name, "Dana's phone");
        // Paired before: the approval page says its old entry goes.
        assert!(!p[0].again);
        assert!(p[1].again);
        assert!(pending(&json!({})).is_empty());
        // Version 2 for a short address, as alpd's SVG (25 modules).
        let (n, cells) = qr("https://192.168.1.23").unwrap();
        assert_eq!((n, cells.len()), (25, 625));
        // The three finder patterns: top-left corner dark.
        assert!(cells[0] && cells[n - 1] && cells[n * (n - 1)]);
        assert_eq!(left(125), ("2".to_string(), "05".to_string()));
    }
    #[test]
    fn setup_place_comes_first() {
        use super::setup::{Step, step};
        // On the stick, nothing set up: the place before the password.
        let w = json!({"setup": {"place": "choose"}, "lock": {"state": "setup"}});
        assert_eq!(step(&w), Some(Step::Place));
        // Installed from this stick: restart into the disk, even though no
        // password was set here.
        let w = json!({"setup": {"place": "installed"}, "lock": {"state": "setup"}});
        assert_eq!(step(&w), Some(Step::Installed));
        // Done (or an older alpd without the field): the usual order.
        for place in [json!("done"), Value::Null] {
            let w = json!({"setup": {"place": place}, "lock": {"state": "setup"}});
            assert_eq!(step(&w), Some(Step::Password));
        }
        let w = json!({"setup": {"place": "done"}, "lock": {"state": "open"},
            "console": {"state": "open"}, "pool": "waiting",
            "archive": {"state": "none", "job": null}});
        assert!(matches!(step(&w), Some(Step::Pool { start: true, .. })));
    }

    #[test]
    fn places_for_the_archive() {
        use super::place::{list, signature, skip_where};
        let v = json!({"candidates": [
            {"partuuid": "a", "name": "sdb1", "label": "Photos", "fs": "exfat",
             "disk_model": "Samsung T7", "size_bytes": 500_000_000_000u64,
             "free_bytes": 400_000_000_000u64, "max_size_bytes": 399_000_000_000u64,
             "usable": true, "recommended": true},
            {"partuuid": "b", "name": "sdc1", "label": "", "fs": "exfat",
             "size_bytes": 4_000_000_000u64, "free_bytes": 3_500_000_000u64, "usable": true},
            {"partuuid": "c", "name": "sdd1", "fs": "vfat", "size_bytes": 16_000_000_000u64,
             "usable": false, "reason": "FAT32 can't hold the archive.", "code": "ALP-STO-103"},
            {"name": "no partuuid"}]});
        let l = list(&v);
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].title, "Photos");
        assert_eq!(l[0].line, "Samsung T7 · 500 GB · EXFAT");
        assert_eq!(l[0].room_bytes, 399_000_000_000);
        assert!(l[0].usable && l[0].recommended && !l[0].small());
        // No label: the partition name; small: the warning; no room given:
        // the free space.
        assert_eq!(l[1].title, "sdc1");
        assert!(l[1].small());
        assert_eq!(l[1].room_bytes, 3_500_000_000);
        assert!(!l[2].usable);
        assert_eq!(l[2].code.as_deref(), Some("ALP-STO-103"));
        assert_ne!(signature(&l), signature(&l[..2]));
        assert!(list(&json!({})).is_empty());
        assert_eq!(skip_where(&["recovery".into()]), ["recovery", "where"]);
        assert_eq!(skip_where(&["where".into()]), ["where"]);
    }

    #[test]
    fn one_list_of_every_disk_that_can_hold_the_archive() {
        use super::place::{RowKind, list, rows, rows_signature};
        // A USB disk with an exFAT partition (folder, nothing erased), an
        // internal data disk with only an unreadable partition (erased
        // whole), an internal disk with Windows (greyed), the stick (not
        // shown), and a FAT32 USB stick (greyed with the places' reason).
        let places = list(&json!({"candidates": [
            {"partuuid": "a", "disk": "sdb", "name": "sdb1", "label": "Photos", "fs": "exfat",
             "size_bytes": 500_000_000_000u64, "free_bytes": 400_000_000_000u64,
             "usable": true, "recommended": true},
            {"partuuid": "c", "disk": "sdd", "name": "sdd1", "fs": "vfat",
             "size_bytes": 16_000_000_000u64, "usable": false,
             "reason": "FAT32 can't hold the archive.", "code": "ALP-STO-103"}]}));
        let disks = super::install::disks(&json!({"disks": [
            {"name": "sda", "usable": false, "transport": "usb",
             "reason": {"key": "boot_stick", "text": "stick"}},
            {"name": "sdb", "usable": true, "transport": "usb", "roles": ["data"],
             "contents": ["exfat \"Photos\" (500 GB)"]},
            {"name": "nvme0n1", "usable": false, "transport": "nvme",
             "reason": {"key": "holds_windows", "text": "Holds Windows."}},
            {"name": "nvme1n1", "usable": true, "transport": "nvme", "roles": ["data"],
             "contents": []},
            {"name": "sdd", "usable": false, "transport": "usb"}]}));
        let r = rows(&places, &disks);
        let kinds: Vec<_> = r.iter().map(|r| (r.disk.as_str(), r.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("sdb", RowKind::Folder),
                ("nvme1n1", RowKind::Erase),
                ("nvme0n1", RowKind::Blocked),
                ("sdd", RowKind::Blocked),
            ]
        );
        // The stick is never listed.
        assert!(r.iter().all(|r| r.disk != "sda"));
        // The folder disk could be erased instead (encryption), and says
        // it holds files; the blank disk does not.
        let e = r[0].erasable.as_ref().unwrap();
        assert!(e.holds_files() && e.disk == "sdb");
        assert!(!r[1].erasable.as_ref().unwrap().holds_files());
        // One reason each: the disk list's, else alpd's for the place.
        assert_eq!(r[2].reason.as_ref().unwrap().0, "holds_windows");
        assert_eq!(
            r[3].reason.as_ref().unwrap().1,
            "FAT32 can't hold the archive."
        );
        assert_eq!(r[3].code.as_deref(), Some("ALP-STO-103"));
        // Without the disk list the places stand alone (setup never blocks).
        let alone = rows(&places, &[]);
        assert_eq!(alone.len(), 2);
        assert_eq!(alone[0].kind, RowKind::Folder);
        assert!(alone[0].erasable.is_none());
        assert_eq!(alone[1].kind, RowKind::Blocked);
        assert_ne!(rows_signature(&r), rows_signature(&alone));
        // A disk inside the computer is never erased on the Live way: a
        // folder on it stays, the whole disk is greyed with the reason.
        let places = list(&json!({"candidates": [
            {"partuuid": "i", "disk": "sdi", "name": "sdi1", "fs": "ext4",
             "size_bytes": 500_000_000_000u64, "free_bytes": 400_000_000_000u64,
             "usable": true}]}));
        let disks = super::install::disks(&json!({"disks": [
            {"name": "sdi", "usable": true, "transport": "sata", "roles": ["data"],
             "internal": true, "contents": ["ext4 (500 GB)"]},
            {"name": "sdj", "usable": true, "transport": "sata", "roles": ["data"],
             "internal": true, "contents": []},
            {"name": "sdk", "usable": true, "transport": "usb", "roles": ["data"],
             "internal": false, "contents": []}]}));
        let r = rows(&places, &disks);
        let kinds: Vec<_> = r.iter().map(|r| (r.disk.as_str(), r.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("sdi", RowKind::Folder),
                ("sdk", RowKind::Erase),
                ("sdj", RowKind::Blocked),
            ]
        );
        assert!(r[0].erasable.is_none());
        assert_eq!(r[2].reason.as_ref().unwrap().0, "live_internal");
    }

    /// Three disks for the second-copy tests: a USB disk with a folder
    /// place (erasable), a blank internal disk (erasable), a Windows disk
    /// (greyed), and an exFAT stick whose disk cannot be erased (folder
    /// only).
    fn copy_rows() -> Vec<super::place::Row> {
        use super::place::{list, rows};
        let places = list(&json!({"candidates": [
            {"partuuid": "a", "disk": "sdb", "name": "sdb1", "label": "Photos", "fs": "exfat",
             "size_bytes": 500_000_000_000u64, "free_bytes": 400_000_000_000u64,
             "usable": true, "recommended": true},
            {"partuuid": "a2", "disk": "sdb", "name": "sdb2", "label": "More", "fs": "ext4",
             "size_bytes": 100_000_000_000u64, "free_bytes": 90_000_000_000u64,
             "usable": true},
            {"partuuid": "s", "disk": "sde", "name": "sde1", "label": "Stick", "fs": "exfat",
             "size_bytes": 64_000_000_000u64, "free_bytes": 60_000_000_000u64,
             "usable": true}]}));
        let disks = super::install::disks(&json!({"disks": [
            {"name": "sdb", "usable": true, "transport": "usb", "roles": ["data"],
             "model": "USB disk", "size_bytes": 500_000_000_000u64,
             "contents": ["exfat \"Photos\" (500 GB)"]},
            {"name": "nvme0n1", "usable": false, "transport": "nvme",
             "reason": {"key": "holds_windows", "text": "Holds Windows."}},
            {"name": "nvme1n1", "usable": true, "transport": "nvme", "roles": ["data"],
             "model": "NVMe", "size_bytes": 1_000_000_000_000u64, "contents": []},
            {"name": "sde", "usable": false, "transport": "usb"}]}));
        rows(&places, &disks)
    }

    #[test]
    fn a_stick_restore_starts_only_when_it_erases_nothing() {
        use super::install::{plan, reopen_starts_unasked};
        let ok = plan(&json!({"erases": [], "reopen": ["sdd"], "confirm_token": "ab"}));
        assert!(reopen_starts_unasked(&ok, &["sdd".to_string()]));
        assert!(!reopen_starts_unasked(&ok, &["sde".to_string()]));
        let no_token = plan(&json!({"erases": [], "reopen": ["sdd"]}));
        assert!(!reopen_starts_unasked(&no_token, &["sdd".to_string()]));
        let erases = plan(&json!({"erases": [{"disk": "sdd", "model": "X",
            "size": "2 TB", "contents": []}], "reopen": ["sdd"], "confirm_token": "ab"}));
        assert!(!reopen_starts_unasked(&erases, &["sdd".to_string()]));
        let two = plan(&json!({"erases": [], "reopen": ["sdd", "sde"], "confirm_token": "ab"}));
        assert!(!reopen_starts_unasked(&two, &["sdd".to_string()]));
    }

    #[test]
    fn portable_never_offers_an_erase() {
        use super::place::{RowKind, erasable_disks, portable_only};
        let all = copy_rows();
        assert!(all.iter().any(|r| r.kind == RowKind::Erase));
        let p = portable_only(all);
        assert!(
            p.iter()
                .all(|r| r.kind != RowKind::Erase && r.erasable.is_none())
        );
        assert!(p.iter().any(|r| r.kind == RowKind::Folder));
        assert!(erasable_disks(&p).is_empty());
    }

    fn at(r: &[super::place::Row], disk: &str) -> usize {
        r.iter()
            .position(|x| x.disk == disk && x.kind != super::place::RowKind::Blocked)
            .unwrap()
    }

    #[test]
    fn the_second_copy_is_off_by_default_and_never_the_first_disk() {
        use super::place::{CopyOffer, SecondCopy, copy_offer, erasable_disks, mirror_pair};
        let r = copy_rows();
        let (sdb, nvme1) = (at(&r, "sdb"), at(&r, "nvme1n1"));
        // Off by default: nothing extra is erased.
        let off = SecondCopy::default();
        assert!(!off.on && off.disk.is_none());
        assert_eq!(mirror_pair(&r, Some(sdb), &off), None);
        // One row per erasable disk (sdb has two folder places).
        let all: Vec<&str> = erasable_disks(&r)
            .iter()
            .map(|&i| r[i].disk.as_str())
            .collect();
        assert_eq!(all, ["sdb", "nvme1n1"]);
        // The second disk is picked from the same list, without the first.
        assert_eq!(copy_offer(&r, Some(sdb)), CopyOffer::Ready(vec![nvme1]));
        assert_eq!(copy_offer(&r, Some(nvme1)), CopyOffer::Ready(vec![sdb]));
        // Switched on: the only other disk is picked; both are erased,
        // the one picked in the list first.
        let on = off.switched_on(&r, Some(sdb));
        assert_eq!(on.disk.as_deref(), Some("nvme1n1"));
        let (a, b) = mirror_pair(&r, Some(sdb), &on).unwrap();
        assert_eq!((a.disk.as_str(), b.disk.as_str()), ("sdb", "nvme1n1"));
        assert!(a.holds_files() && !b.holds_files());
        assert_eq!(
            (a.model.as_str(), b.size_bytes),
            ("USB disk", 1_000_000_000_000)
        );
        // Fitting never picks a disk by itself.
        let wish = SecondCopy {
            on: true,
            disk: None,
        };
        assert_eq!(wish.fit(&r, Some(sdb)).disk, None);
        assert_eq!(mirror_pair(&r, Some(sdb), &wish), None);
        // The second disk picked first in the list: it is dropped, never
        // swapped for the other one; the person picks again.
        let both = SecondCopy {
            on: true,
            disk: Some("nvme1n1".into()),
        };
        assert_eq!(
            both.fit(&r, Some(nvme1)),
            SecondCopy {
                on: true,
                disk: None
            }
        );
        assert_eq!(mirror_pair(&r, Some(nvme1), &both), None);
        let again = SecondCopy {
            on: true,
            disk: Some("sdb".into()),
        };
        let (a, b) = mirror_pair(&r, Some(nvme1), &again).unwrap();
        assert_eq!((a.disk.as_str(), b.disk.as_str()), ("nvme1n1", "sdb"));
        // Never the same disk twice, also through its second place.
        let same = SecondCopy {
            on: true,
            disk: Some("sdb".into()),
        };
        let second_place = r
            .iter()
            .position(|x| x.place.as_ref().is_some_and(|p| p.partuuid == "a2"))
            .unwrap();
        assert_eq!(
            copy_offer(&r, Some(second_place)),
            CopyOffer::Ready(vec![nvme1])
        );
        assert_eq!(same.fit(&r, Some(second_place)).disk, None);
        // A disk that cannot be erased never takes part.
        let stick = at(&r, "sde");
        assert_eq!(copy_offer(&r, Some(stick)), CopyOffer::FirstCannot);
        assert_eq!(on.fit(&r, Some(stick)), SecondCopy::default());
        assert_eq!(on.switched_on(&r, Some(stick)), SecondCopy::default());
        assert_eq!(mirror_pair(&r, Some(stick), &on), None);
        assert_eq!(copy_offer(&r, None), CopyOffer::FirstCannot);
    }

    #[test]
    fn a_plan_is_agreed_only_for_the_disks_shown_and_confirmed() {
        use super::install::{Disk, plan, plan_was_agreed as ok};
        let p = plan(&json!({
            "confirm_token": "t",
            "erases": [
                {"name": "sda", "model": "Toshiba", "size": "1 TB", "size_bytes": 1000, "contents": []},
                {"name": "sdb", "model": "WD", "size": "2 TB", "size_bytes": 2000, "contents": ["Windows"]}
            ]
        }));
        let disk = |name: &str, model: &str, bytes: u64, on: &[&str]| Disk {
            name: name.into(),
            model: model.into(),
            size_bytes: bytes,
            contents: on.iter().map(|s| s.to_string()).collect(),
            usable: true,
            ..Disk::default()
        };
        let shown = [
            disk("sda", "Toshiba", 1000, &[]),
            disk("sdb", "WD", 2000, &["Windows"]),
        ];
        let yes = ["sdb".to_string()];
        assert!(ok(&p, &shown, &yes));
        // Not through the delete screens, or another disk was.
        assert!(!ok(&p, &shown, &[]));
        assert!(!ok(&p, &shown, &["sda".to_string()]));
        // Swapped under the same name, or something new on it.
        for other in [
            disk("sda", "Seagate", 1000, &[]),
            disk("sda", "Toshiba", 1001, &[]),
            disk("sda", "Toshiba", 1000, &["Files"]),
        ] {
            assert!(!ok(&p, &[other, shown[1].clone()], &yes));
        }
        // A Windows disk is listed without its contents: the yes on its own
        // delete screens counts, and only that.
        let windows = Disk {
            usable: false,
            ..disk("sdb", "WD", 2000, &[])
        };
        let listed = [shown[0].clone(), windows.clone()];
        assert!(ok(&p, &listed, &yes));
        assert!(!ok(&p, &listed, &[]));
        let swapped = Disk {
            size_bytes: 2001,
            ..windows
        };
        assert!(!ok(&p, &[shown[0].clone(), swapped], &yes));
        // An empty disk that got files since is not that case.
        let was_empty = disk("sdb", "WD", 2000, &[]);
        assert!(!ok(&p, &[shown[0].clone(), was_empty], &yes));
        // A disk the cards never showed; no token; nothing to delete.
        assert!(!ok(&p, &shown[..1], &yes));
        let mut q = p.clone();
        q.confirm_token.clear();
        assert!(!ok(&q, &shown, &yes));
        let mut q = p.clone();
        q.erase_ids.pop();
        assert!(!ok(&q, &shown, &yes));
        q.erases.clear();
        q.erase_ids.clear();
        assert!(!ok(&q, &shown, &yes));
    }

    #[test]
    fn the_confirmed_disks_start_only_when_the_fresh_plan_erases_exactly_them() {
        use super::install::{Plan, plan, plan_erases, plan_starts_unasked};
        use super::place::Erasable;
        let ok = |p: &Plan, d: &[Erasable]| plan_erases(p, d, false);
        let e = |d: &str, m: &str, b: u64, c: &[&str]| Erasable {
            disk: d.into(),
            contents: c.iter().map(|s| s.to_string()).collect(),
            model: m.into(),
            size_bytes: b,
        };
        const TB: u64 = 1_000_000_000_000;
        let files = "exfat \"Photos\" (500 GB)";
        let p = plan(&json!({"erases": [
            {"name": "nvme1n1", "model": "M", "size": "1 TB", "size_bytes": TB, "contents": []},
            {"name": "sdb", "model": "U", "size": "500 GB", "size_bytes": TB / 2,
             "contents": [files]}],
            "pool": {"data_profile": "raid1"}}));
        let (a, b) = (e("sdb", "U", TB / 2, &[files]), e("nvme1n1", "M", TB, &[]));
        // Both, in any order.
        assert!(ok(&p, &[a.clone(), b.clone()]));
        assert!(ok(&p, &[b.clone(), a.clone()]));
        // One of them only, or contents changed meanwhile: asked again.
        assert!(!ok(&p, std::slice::from_ref(&a)));
        assert!(!ok(
            &p,
            &[a.clone(), e("nvme1n1", "M", TB, &["ntfs (1 TB)"])]
        ));
        assert!(!ok(&p, &[]));
        // The same disk twice is not two disks.
        assert!(!ok(&p, &[b.clone(), b.clone()]));
        // Another disk under the same name (other model or size, also
        // blank): asked again.
        assert!(!ok(&p, &[a.clone(), e("nvme1n1", "Other", TB, &[])]));
        assert!(!ok(&p, &[a.clone(), e("nvme1n1", "M", TB / 4, &[])]));
        // Two disks that would not be a mirror: asked again.
        let mut single = p.clone();
        single.data_profile = "single".into();
        assert!(!ok(&single, &[a.clone(), b.clone()]));
        // Unless one big space was chosen, and then never a mirror.
        assert!(plan_erases(&single, &[a.clone(), b.clone()], true));
        assert!(!plan_erases(&p, &[a.clone(), b.clone()], true));
        // One disk, as before (its profile is not asked).
        let one = plan(
            &json!({"erases": [{"name": "sdb", "model": "U", "size_bytes": TB / 2,
            "contents": []}], "pool": {"data_profile": "dup"}}),
        );
        assert!(ok(&one, &[e("sdb", "U", TB / 2, &[])]));
        assert!(!ok(&one, &[e("sdb", "V", TB / 2, &[])]));
        assert!(!ok(&one, &[e("sdb", "U", TB / 2, &[]), b]));
        // A list without exact sizes never starts unasked.
        let unsized_ = plan(&json!({"erases": [{"name": "sdb", "model": "U", "contents": []}]}));
        assert!(!ok(&unsized_, &[e("sdb", "U", 0, &[])]));
        // R03 claim 2: the twin of a confirmed disk (same name, model, size
        // and words for what is on it) has another token: asked again.
        let old = "an old ALP-Archive";
        let now = |token: &str| {
            plan(
                &json!({"erases": [{"name": "sdb", "model": "U", "size_bytes": TB / 2,
                "contents": [old]}], "pool": {"data_profile": "dup"}, "confirm_token": token}),
            )
        };
        let agreed = [e("sdb", "U", TB / 2, &[old])];
        assert!(plan_starts_unasked(&now("aa"), &agreed, false, "aa"));
        assert!(!plan_starts_unasked(&now("bb"), &agreed, false, "aa"));
        // Nothing was agreed to by its token: only an empty disk.
        assert!(!plan_starts_unasked(&now("aa"), &agreed, false, ""));
        assert!(plan_starts_unasked(
            &one,
            &[e("sdb", "U", TB / 2, &[])],
            false,
            ""
        ));
    }

    #[test]
    fn the_second_copy_needs_two_erasable_disks() {
        use super::place::{CopyOffer, SecondCopy, copy_offer, mirror_pair, rows};
        let r = copy_rows();
        let sdb = at(&r, "sdb");
        // Only one erasable disk left (the blank one unplugged).
        let one: Vec<_> = r.iter().filter(|x| x.disk != "nvme1n1").cloned().collect();
        let sdb1 = at(&one, "sdb");
        assert_eq!(copy_offer(&one, Some(sdb1)), CopyOffer::TooFew);
        let on = SecondCopy {
            on: true,
            disk: Some("nvme1n1".into()),
        };
        // Switched off by itself, and nothing extra is erased.
        assert_eq!(on.fit(&one, Some(sdb1)), SecondCopy::default());
        assert_eq!(mirror_pair(&one, Some(sdb1), &on), None);
        // No disk at all.
        assert_eq!(copy_offer(&rows(&[], &[]), None), CopyOffer::TooFew);
        // Several others: none is picked for the person.
        let three = {
            let mut v = r.clone();
            let mut extra = v[at(&r, "nvme1n1")].clone();
            extra.disk = "sdc".into();
            extra.erasable.as_mut().unwrap().disk = "sdc".into();
            v.push(extra);
            v
        };
        let want = SecondCopy::default().switched_on(&three, Some(sdb));
        assert!(want.on);
        assert_eq!(want.disk, None);
        assert_eq!(mirror_pair(&three, Some(sdb), &want), None);
        let picked = SecondCopy {
            on: true,
            disk: Some("sdc".into()),
        };
        let (_, b) = mirror_pair(&three, Some(sdb), &picked).unwrap();
        assert_eq!(b.disk, "sdc");
    }

    #[test]
    fn keeping_the_stick_asks_no_disk_first() {
        use super::setup::{Step, step, step_with};
        // alpd says "choose" until the password is set: once "keep running"
        // was picked on this screen, the protect and password pages follow.
        let w = json!({"setup": {"place": "choose"}, "lock": {"state": "setup"},
            "hardware": {"on_stick": true}, "pool": "none"});
        assert_eq!(step(&w), Some(Step::Place));
        assert_eq!(step_with(&w, true), Some(Step::Password));
        // Installed from this stick still wins.
        let w = json!({"setup": {"place": "installed"}, "lock": {"state": "setup"}});
        assert_eq!(step_with(&w, true), Some(Step::Installed));
    }

    #[test]
    fn back_or_cancel_after_the_point_of_no_return() {
        use super::setup::{After, Leave, Prep, Step, after_of, leave_after, step};
        let en: Value =
            serde_json::from_str(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        let pool = |stoppable| Step::Pool {
            start: false,
            percent: 10,
            message: String::new(),
            failed: None,
            one_missing: false,
            stoppable,
        };
        // Pages before "Set up ALP-OS" send nothing: Back is always free.
        for s in [
            Step::Place,
            Step::Password,
            Step::Disks,
            Step::Where {
                failed: None,
                skipped: vec![],
                locked: false,
            },
        ] {
            assert_eq!(after_of(&s, false), None, "{s:?}");
        }
        let words = Step::Preparing(Prep::Words);
        let cases = [
            (
                Step::Preparing(Prep::Installing {
                    percent: 3,
                    message: String::new(),
                }),
                false,
                After::Installing,
            ),
            (Step::Preparing(Prep::Start), false, After::Preparing),
            (Step::Preparing(Prep::Ready), false, After::Preparing),
            (pool(true), false, After::Making { stoppable: true }),
            (pool(false), false, After::Making { stoppable: false }),
            (Step::Installed, false, After::Installed),
            (words.clone(), false, After::Words),
            (words, true, After::WordsCheck),
            (Step::Recovery, false, After::Words),
            (Step::Recovery, true, After::WordsCheck),
            (
                Step::Words {
                    running: false,
                    percent: 0,
                    message: String::new(),
                    failed: None,
                },
                false,
                After::Reopen,
            ),
            (Step::Phone, false, After::Phone),
        ];
        for (s, checking, page) in cases {
            assert_eq!(after_of(&s, checking), Some(page), "{s:?}");
            match leave_after(page) {
                // Back only to the same words again; Cancel only while
                // alpd can stop the work.
                Leave::Back => assert_eq!(page, After::WordsCheck),
                Leave::Cancel => assert_eq!(page, After::Making { stoppable: true }),
                // Otherwise plain words why, in the shared texts.
                Leave::Stay(key) => assert!(en[key].is_string(), "{key} missing in en.json"),
            }
        }
        // alpd stops only a folder being made (`archive/cancel`), never the
        // encrypted pool, and not twice.
        let at = |pool: &str, state: &str| {
            json!({"lock": {"state": "open", "protection": "console"},
                "console": {"state": "open"}, "hardware": {"on_stick": true},
                "setup": {"place": "done", "finished": false},
                "pool": pool, "archive": {"state": "creating",
                    "job": {"id": "archive.create", "state": state, "percent": 5, "message": ""}}})
        };
        let stop = |w: &Value| match step(w) {
            Some(Step::Pool { stoppable, .. }) => stoppable,
            other => panic!("{other:?}"),
        };
        assert!(stop(&at("none", "running")));
        assert!(!stop(&at("none", "cancelling")));
        assert!(!stop(&at("waiting", "running")));
    }

    #[test]
    fn the_where_step_on_the_stick() {
        use super::setup::{Step, locked_files, step};
        let at = |protection: &str, pool: &str, archive: Value, skipped: Value| {
            json!({"lock": {"state": "open", "protection": protection},
                "console": {"state": "open"}, "hardware": {"on_stick": true},
                "setup": {"place": "done", "finished": false, "skipped": skipped},
                "pool": pool, "archive": archive})
        };
        let none = json!({"state": "none", "job": null, "recovery": "none"});
        let where_ = |failed: Option<&str>, skipped: &[&str]| {
            Some(Step::Where {
                locked: false,
                failed: failed.map(str::to_string),
                skipped: skipped.iter().map(|s| s.to_string()).collect(),
            })
        };
        // No archive yet: where, for every protection level; the pool
        // is offered only with encryption.
        for p in ["none", "console", "password", "strong"] {
            let Some(Step::Where { locked, .. }) = step(&at(p, "none", none.clone(), json!([])))
            else {
                panic!("where for {p}");
            };
            assert_eq!(locked, matches!(p, "password" | "strong"), "{p}");
        }
        assert_eq!(
            step(&at("none", "none", none.clone(), json!([]))),
            where_(None, &[])
        );
        // Put off with "Later": no archive, so no phone step either (a
        // phone could not connect); setup waits on the home screen.
        assert_eq!(
            step(&at("none", "none", none.clone(), json!(["where"]))),
            None
        );
        // Installed system (not on the stick): never the where page.
        let mut w = at("none", "none", none.clone(), json!([]));
        w["hardware"]["on_stick"] = false.into();
        assert_ne!(step(&w), where_(None, &[]));
        // A protected pool chosen from the where page: the pool steps.
        assert!(matches!(
            step(&at("password", "waiting", none.clone(), json!([]))),
            Some(Step::Pool { start: true, .. })
        ));
        // The folder being made: the progress page, never create-pool.
        let making = json!({"state": "creating", "recovery": "none",
            "job": {"id": "archive.create", "state": "running", "percent": 30, "message": "Checking the disk"}});
        assert_eq!(
            step(&at("none", "none", making, json!([]))),
            Some(Step::Pool {
                start: false,
                percent: 30,
                message: "Checking the disk".into(),
                failed: None,
                one_missing: false,
                stoppable: true
            })
        );
        // It failed: back to the where page with alpd's words.
        let failed = json!({"state": "none", "recovery": "none",
            "job": {"id": "archive.create", "state": "failed", "message": "m",
                    "error": {"message": "The disk is too slow."}}});
        assert_eq!(
            step(&at("console", "none", failed, json!([]))),
            where_(Some("The disk is too slow."), &[])
        );
        // Made, not encrypted: no recovery step (owner 2026-11-29).
        let plain = json!({"state": "open", "recovery": "none", "encrypted": false,
            "job": {"id": "archive.create", "state": "done"}});
        assert_eq!(
            step(&at("none", "none", plain.clone(), json!([]))),
            Some(Step::Phone)
        );
        // Made and encrypted: the recovery words.
        let locked = json!({"state": "open", "recovery": "none", "encrypted": true, "job": null});
        assert_eq!(
            step(&at("password", "none", locked, json!([]))),
            Some(Step::Recovery)
        );
        // An older alpd without archive.encrypted: the protection level.
        let old = json!({"state": "open", "recovery": "none", "job": null});
        assert_eq!(
            step(&at("strong", "none", old.clone(), json!([]))),
            Some(Step::Recovery)
        );
        assert_eq!(
            step(&at("console", "none", old, json!([]))),
            Some(Step::Phone)
        );
        // An installed pool says itself whether it is locked.
        assert!(locked_files(&json!({"lock": {"protection": "console"},
            "archive": {"encrypted": true}})));
        assert!(!locked_files(&json!({"lock": {"protection": "password"},
            "archive": {"encrypted": false}})));
    }

    /// Laptop report 0.2.88 (stick, first start), in the order of demo
    /// 0.28: disk step ("Later"), encrypt, password. The password is asked once,
    /// the answers survive every state read while it is saved, and nothing
    /// moves on by itself before it is saved.
    #[test]
    fn the_password_is_asked_once_and_setup_waits_for_it() {
        use super::setup::{
            OUT_LIMIT, PwAnswers, PwPage, PwSave, SIGNED_OUT_GRACE, Step, holds_signed_out,
            password_page, saving_holds, step_with,
        };
        let stick = PwAnswers {
            place: true,
            ..PwAnswers::default()
        };
        // Nothing answered yet: where the archive goes, first.
        assert_eq!(password_page(stick), PwPage::Where);
        // A place chosen: encrypt or keep open, then the password form.
        let placed = PwAnswers {
            chosen: true,
            ..stick
        };
        assert_eq!(password_page(placed), PwPage::Protect);
        // A new archive is named before the password, after the lock
        // question; a password typed before stays.
        for held in [false, true] {
            let a = PwAnswers {
                unnamed: true,
                encrypt: true,
                held,
                ..placed
            };
            assert_eq!(password_page(a), PwPage::Name);
            assert_eq!(
                password_page(PwAnswers { chosen: false, ..a }),
                PwPage::Where
            );
        }
        let later = PwAnswers {
            encrypt: true,
            ..placed
        };
        assert_eq!(password_page(later), PwPage::Password);
        // A password typed before the place (Back to the place page) does
        // not skip the place question.
        let typed = PwAnswers {
            held: true,
            ..stick
        };
        assert_eq!(password_page(typed), PwPage::Where);
        // Answered: the password is being saved. "Please wait", never the
        // empty password form again (the typed password is no longer
        // held: it went out with the call).
        let saving = PwAnswers {
            held: false,
            saving: true,
            ..later
        };
        assert_eq!(password_page(saving), PwPage::Saving);
        // An installed system has no disk question; a password typed
        // before never skips the lock question.
        let installed = PwAnswers {
            held: true,
            ..PwAnswers::default()
        };
        assert_eq!(password_page(installed), PwPage::Protect);
        // Everything answered: the summary, never a send by itself.
        let answered = PwAnswers {
            held: true,
            encrypt: true,
            ..PwAnswers::default()
        };
        assert_eq!(password_page(answered), PwPage::Summary);
        // While it is saved, alpd still says Password (not saved yet) or
        // Where (saved, "Later" not sent yet): the wait page holds.
        let w = json!({"setup": {"place": "choose"}, "lock": {"state": "setup"},
            "hardware": {"on_stick": true}, "pool": "none",
            "console": {"state": "open"}, "archive": {"state": "none", "job": null}});
        let s = step_with(&w, true).unwrap();
        assert_eq!(s, Step::Password);
        assert!(saving_holds(&s));
        assert!(saving_holds(&Step::Where {
            failed: None,
            skipped: vec![],
            locked: true
        }));
        // The archive could not be made, and no read saw it running: the
        // wait ends with the reason, never a wait without an end (0.3.5).
        let mut bad = w.clone();
        bad["lock"] = json!({"state": "open", "protection": "none"});
        bad["archive"]["job"] = json!({"id": "archive.create", "state": "failed",
            "error": {"message": "The disk is read-only."}});
        let s = step_with(&bad, true).unwrap();
        assert!(matches!(&s, Step::Where { failed: Some(e), .. } if e == "The disk is read-only."));
        assert!(!saving_holds(&s));
        // Once alpd moves on, the wait ends.
        assert!(!saving_holds(&Step::Phone));
        assert!(!saving_holds(&Step::Recovery));
        // Laptop report 0.2.93: while password/setup runs, alpd has
        // mounted the index but the cookie comes only with the answer, so
        // reads say signed out. No setup step then (the screen used to
        // drop its answers and show the sign-in page): the wait holds.
        let mut out = w.clone();
        out["lock"]["state"] = "open".into();
        out["console"]["state"] = "locked".into();
        assert_eq!(step_with(&out, true), None);
        assert!(holds_signed_out(
            &out,
            PwSave::Out(std::time::Duration::from_secs(5))
        ));
        // A request that never answered (its worker died) stops holding.
        assert!(!holds_signed_out(&out, PwSave::Out(OUT_LIMIT)));
        assert!(OUT_LIMIT > std::time::Duration::from_secs(180));
        assert!(holds_signed_out(
            &out,
            PwSave::Answered(std::time::Duration::from_secs(2))
        ));
        // Not saving, or long after the answer: a real sign-out.
        assert!(!holds_signed_out(&out, PwSave::Idle));
        assert!(!holds_signed_out(&out, PwSave::Answered(SIGNED_OUT_GRACE)));
        // Signed in: nothing to hold.
        assert!(!holds_signed_out(
            &w,
            PwSave::Out(std::time::Duration::ZERO)
        ));
        // No password saved yet: always the password step, whatever else
        // the state says (no jump to the phone step while idle).
        for skipped in [json!([]), json!(["where", "recovery"])] {
            let mut w = w.clone();
            w["setup"]["place"] = "done".into();
            w["setup"]["skipped"] = skipped;
            assert_eq!(step_with(&w, false), Some(Step::Password));
            assert_eq!(step_with(&w, true), Some(Step::Password));
        }
    }

    #[test]
    fn setup_asks_the_photos_disks_on_a_choose_seed() {
        use setup::{Step, step};
        // Before the password: the password page (the disks follow it).
        let w = json!({"lock": {"state": "setup"}, "pool": "choose"});
        assert_eq!(step(&w), Some(Step::Password));
        // After it: the disks, never create-pool.
        let w = json!({"lock": {"state": "open"}, "console": {"state": "open"},
            "setup": {"finished": false}, "pool": "choose",
            "archive": {"state": "none", "job": null}});
        assert_eq!(step(&w), Some(Step::Disks));
        // Chosen: the seed has members, the pool is made.
        let mut w = w;
        w["pool"] = json!("waiting");
        assert!(matches!(step(&w), Some(Step::Pool { start: true, .. })));
    }

    /// Setup v3 (owner 2026-12-05): going back never loses an answer; a
    /// later answer is cleared only when an earlier one makes it
    /// impossible (no password: no encryption), and the page says so.
    #[test]
    fn setup_v3_answers_survive_going_back() {
        use super::setup::{PwChoice, can_encrypt, encrypt_after, password_set};
        assert!(can_encrypt(PwChoice::Set));
        assert!(!can_encrypt(PwChoice::NoPassword));
        // Asked before the password (demo 0.28), which setup then needs.
        assert!(can_encrypt(PwChoice::Unset));
        // No password clears "encrypt", and only that.
        assert_eq!(encrypt_after(PwChoice::NoPassword, Some(true)), None);
        assert_eq!(
            encrypt_after(PwChoice::NoPassword, Some(false)),
            Some(false)
        );
        assert_eq!(encrypt_after(PwChoice::Set, Some(true)), Some(true));
        assert_eq!(encrypt_after(PwChoice::Set, None), None);
        // The whole disk on the stick is always encrypted (ADR 0029): never
        // without a password.
        assert!(super::setup::whole_disk_allowed(PwChoice::Set));
        assert!(!super::setup::whole_disk_allowed(PwChoice::NoPassword));
        // Coming back to the password page: "already set", not empty.
        assert!(password_set(PwChoice::Set));
        assert!(password_set(PwChoice::NoPassword));
        assert!(!password_set(PwChoice::Unset));
    }

    /// Setup v3 (ADR 0034): installed from the stick, the archive is
    /// prepared still from the stick; the loading page follows alpd's
    /// install job, then its install session (`install.target`).
    #[test]
    fn setup_v3_prepares_the_archive_before_the_restart() {
        use super::setup::{Prep, Step, step};
        let at = |job: serde_json::Value, target: serde_json::Value| {
            json!({"setup": {"place": "preparing"}, "lock": {"state": "setup"},
                "install": {"available": true, "job": job, "target": target}})
        };
        let running = json!({"running": true, "percent": 40, "message": "Copying…"});
        assert_eq!(
            step(&at(running, Value::Null)),
            Some(Step::Preparing(Prep::Installing {
                percent: 40,
                message: "Copying…".into()
            }))
        );
        let ok = json!({"running": false, "result": "ok", "percent": 100});
        assert_eq!(
            step(&at(ok.clone(), Value::Null)),
            Some(Step::Preparing(Prep::Start))
        );
        assert_eq!(
            step(&at(
                ok.clone(),
                json!({"state": "running", "message": "Locking…"})
            )),
            Some(Step::Preparing(Prep::Running("Locking…".into())))
        );
        assert_eq!(
            step(&at(
                ok.clone(),
                json!({"state": "failed", "error": {"code": "ALP-INST-409", "message": "the index"}})
            )),
            Some(Step::Preparing(Prep::Failed(
                "the index (ALP-INST-409)".into()
            )))
        );
        assert_eq!(
            step(&at(ok.clone(), json!({"state": "words"}))),
            Some(Step::Preparing(Prep::Words))
        );
        assert_eq!(
            step(&at(ok.clone(), json!({"state": "ready"}))),
            Some(Step::Preparing(Prep::Ready))
        );
        // Closed: alpd says installed, the restart page.
        let mut done = at(ok, json!({"state": "done"}));
        done["setup"]["place"] = "installed".into();
        assert_eq!(step(&done), Some(Step::Installed));
    }

    #[test]
    fn setup_reopens_an_old_archive_with_the_words() {
        use super::setup::{Step, step};
        let at = |pool: &str, job: Value| {
            step(
                &json!({"lock": {"state": "open"}, "console": {"state": "open"},
                "setup": {"finished": false}, "pool": pool,
                "archive": {"state": "none", "recovery": "none", "job": job}}),
            )
        };
        // The password comes first: the index must be open.
        assert_eq!(
            step(&json!({"lock": {"state": "setup"}, "pool": "reopen"})),
            Some(Step::Password)
        );
        assert_eq!(
            at("reopen", Value::Null),
            Some(Step::Words {
                running: false,
                percent: 0,
                message: String::new(),
                failed: None
            })
        );
        let run = json!({"id": "archive.reopen", "state": "running", "percent": 50,
            "message": "Opening disk 1 of 2"});
        assert!(matches!(
            at("reopen", run),
            Some(Step::Words {
                running: true,
                percent: 50,
                ..
            })
        ));
        let wrong = json!({"id": "archive.reopen", "state": "failed",
            "error": {"key": "recovery.wrong", "message": "These words do not open it."}});
        let Some(Step::Words {
            failed: Some((key, _)),
            running: false,
            ..
        }) = at("reopen", wrong)
        else {
            panic!("wrong words keep the words page");
        };
        assert_eq!(key, "recovery.wrong");
        // Done: the archive is made; the usual steps follow.
        let done = json!({"id": "archive.reopen", "state": "done"});
        assert!(!matches!(at("made", done), Some(Step::Words { .. })));
        // Another job's leftovers do not show on the words page.
        let other = json!({"id": "archive.create", "state": "failed", "message": "x"});
        assert!(matches!(
            at("reopen", other),
            Some(Step::Words { failed: None, .. })
        ));
    }

    #[test]
    fn setup_steps_in_order() {
        use super::setup::{Step, asked, step};
        assert_eq!(
            step(&json!({"lock": {"state": "setup"}})),
            Some(Step::Password)
        );
        let open = |extra: Value| {
            let mut w = json!({"lock": {"state": "open"}, "console": {"state": "open"},
                "setup": {"finished": false, "skipped": []}, "pool": "made",
                "archive": {"state": "open", "recovery": "none", "job": null, "encrypted": true}});
            if let (Some(o), Some(e)) = (w.as_object_mut(), extra.as_object()) {
                for (k, v) in e {
                    o.insert(k.clone(), v.clone());
                }
            }
            w
        };
        // Signed out, or finished: no setup page.
        assert_eq!(step(&open(json!({"console": {"state": "locked"}}))), None);
        assert_eq!(step(&open(json!({"setup": {"finished": true}}))), None);
        // The pool still to make: start it once.
        let w = open(json!({"pool": "waiting", "archive": {"state": "none", "job": null}}));
        assert!(matches!(step(&w), Some(Step::Pool { start: true, .. })));
        let w = open(json!({"pool": "waiting", "archive": {"state": "creating",
            "job": {"id": "archive.create", "state": "running", "percent": 50, "message": "Locking"}}}));
        assert_eq!(
            step(&w),
            Some(Step::Pool {
                start: false,
                percent: 50,
                message: "Locking".into(),
                failed: None,
                one_missing: false,
                stoppable: false
            })
        );
        let w = open(json!({"pool": "waiting", "archive": {"state": "failed",
            "job": {"id": "archive.create", "state": "failed", "percent": 50, "message": "m",
                    "error": {"message": "A disk changed."}}}}));
        assert!(
            matches!(step(&w), Some(Step::Pool { start: false, failed: Some(ref f), .. }) if f == "A disk changed.")
        );
        // A disk of the old archive is missing: the page offers a way on.
        let w = open(json!({"pool": "waiting", "archive": {"state": "failed",
            "job": {"id": "archive.create", "state": "failed",
                    "error": {"key": "restore.one_missing", "message": "m"}}}}));
        assert!(matches!(
            step(&w),
            Some(Step::Pool {
                one_missing: true,
                ..
            })
        ));
        // Made: the recovery code, unless skipped; then the phone.
        assert_eq!(step(&open(json!({}))), Some(Step::Recovery));
        assert_eq!(
            step(&open(
                json!({"setup": {"finished": false, "skipped": ["recovery"]}})
            )),
            Some(Step::Phone)
        );
        assert_eq!(
            step(&open(
                json!({"archive": {"state": "open", "recovery": "set", "encrypted": true}})
            )),
            Some(Step::Phone)
        );
        // Not encrypted (owner 2026-11-29): no recovery step at all.
        assert_eq!(
            step(&open(
                json!({"archive": {"state": "open", "recovery": "none", "encrypted": false}})
            )),
            Some(Step::Phone)
        );
        assert_eq!(asked(&json!({"check": [2, 9, 14]})), Some([2, 9, 14]));
        assert_eq!(asked(&json!({"check": [0, 9, 14]})), None);
        assert_eq!(asked(&json!({"check": [2, 9]})), None);
    }

    #[test]
    fn one_way_to_say_how_full() {
        use super::home::percent;
        assert_eq!(percent(42_931_826_688 - 21_489_299_456, 42_931_826_688), 50);
        assert_eq!((percent(0, 9), percent(1, 9_000), percent(5, 0)), (0, 1, 0));
        assert_eq!((percent(8_999, 9_000), percent(9_000, 9_000)), (99, 100));
        assert_eq!((percent(895, 1000), percent(894, 1000)), (90, 89));
    }

    #[test]
    fn a_fully_connected_phone_ends_the_phone_step() {
        use super::setup::connected_phone;
        // Paired and signed in: its name, else its model.
        let app = json!({"pairing": {"devices": [
            {"serial": "10CD", "name": "Old", "revoked": true, "connected": true},
            {"serial": "10AB", "name": " ", "model": "SM-S911N", "connected": true}
        ]}});
        assert_eq!(connected_phone(&app).as_deref(), Some("SM-S911N"));
        // Paired but not signed in yet: not connected.
        let half =
            json!({"pairing": {"devices": [{"serial": "10AB", "name": "A", "connected": false}]}});
        assert_eq!(connected_phone(&half), None);
        // Only revoked phones, or an entry without a serial: none yet.
        let gone = json!({"pairing": {"devices": [{"serial": "1", "name": "A", "revoked": true, "connected": true}, {"name": "B", "connected": true}]}});
        assert_eq!(connected_phone(&gone), None);
        // A sign-in without pairing (compatibility mode) does not count.
        let temp = json!({"phone": {"phones": 1, "devices": [{"name": "Pixel"}]}});
        assert_eq!(connected_phone(&temp), None);
        assert_eq!(connected_phone(&json!({})), None);
    }
}
