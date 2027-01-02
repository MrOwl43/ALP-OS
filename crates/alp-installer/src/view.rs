// SPDX-License-Identifier: AGPL-3.0-or-later
//! The installer as the screen sees it: the disk list and a plan as JSON.
//! `alpd` runs `alp-installer disks` and `alp-installer plan ...` (as
//! root) and passes these documents to the native screen unchanged, so the
//! screen never guesses at a disk. Field names are a contract with
//! `alp-screen` (`model::install`).

use alp_hw::RaidProfile;
use alp_hw::inspect::blockdev::{
    Assessed, Contents, Context, Disk, Role, Transport, Verdict, maybe_one_archive, size_text,
};
use alp_hw::inspect::{archive_share, disk_rules};
use serde_json::{Value, json};

use crate::plan::InstallPlan;

fn transport(t: Transport) -> &'static str {
    match t {
        Transport::Sata => "sata",
        Transport::Nvme => "nvme",
        Transport::Usb => "usb",
        Transport::Mmc => "mmc",
        Transport::Emmc => "emmc",
        Transport::Virtio => "virtio",
        Transport::Other => "other",
    }
}

fn role(r: &Role) -> &'static str {
    match r {
        Role::SystemAndData => "system_and_data",
        Role::System => "system",
        Role::Data => "data",
    }
}

fn contents(c: &Contents) -> Value {
    match c {
        Contents::Empty => json!([]),
        Contents::Files(lines) => json!(lines),
    }
}

pub fn profile(p: RaidProfile) -> &'static str {
    match p {
        RaidProfile::Single => "single",
        RaidProfile::Dup => "dup",
        RaidProfile::Raid1 => "raid1",
        RaidProfile::Raid1c3 => "raid1c3",
        RaidProfile::Raid10 => "raid10",
    }
}

fn os_name(os: disk_rules::DesktopOs) -> &'static str {
    match os {
        disk_rules::DesktopOs::Windows => "windows",
        disk_rules::DesktopOs::MacOs => "macos",
        disk_rules::DesktopOs::Linux => "linux",
        disk_rules::DesktopOs::ChromeOs => "chrome_os",
        disk_rules::DesktopOs::Other => "other_os",
    }
}

fn confirm_list(c: &[disk_rules::Confirm]) -> Value {
    use disk_rules::Confirm::*;
    json!(
        c.iter()
            .map(|c| match c {
                LiveStartsOnlyFromStick => "live_stick_only",
                Popup => "popup",
                Stop => "stop",
                LastChance => "last_chance",
            })
            .collect::<Vec<_>>()
    )
}

/// One offer of the 0.3 disk rules ([`disk_rules::offer`]) as JSON, for
/// the screen's disk cards: `show` is `hidden`, `locked` (with `why`) or
/// `pick` (with `actions`, `caution`, `group`).
fn offer_json(o: &disk_rules::Offer) -> Value {
    use disk_rules::{Action, Group, Locked, Loss, Offer};
    match o {
        Offer::Hidden => json!({"show": "hidden"}),
        Offer::Locked(l) => json!({"show": "locked", "why": match l {
            Locked::StartStick => "start_stick".to_string(),
            Locked::ChosenForSystem => "chosen_for_system".into(),
            Locked::HoldsOs(os) => format!("holds_{}", os_name(*os)),
            Locked::NeedsFullInstall => "needs_full_install".into(),
            Locked::ChooseRestore => "choose_restore".into(),
        }}),
        Offer::Pick {
            actions,
            caution,
            group,
        } => json!({
            "show": "pick",
            "group": match group {
                Group::OldArchives => "old_archives",
                Group::Disks => "disks",
            },
            "caution": caution.map(os_name),
            "actions": actions.iter().map(|a| match a {
                Action::Use => json!({"do": "use"}),
                Action::Folder => json!({"do": "folder"}),
                Action::Restore => json!({"do": "restore"}),
                Action::DestroyArchive { confirm } => {
                    json!({"do": "destroy", "confirm": confirm_list(confirm)})
                }
                Action::Delete { loss, confirm } => json!({
                    "do": "delete",
                    "loss": match loss {
                        Loss::Os(os) => os_name(*os),
                        Loss::AlpOs => "alp_os",
                        Loss::Files => "files",
                        Loss::OldArchive => "old_archive",
                        Loss::Encrypted => "encrypted",
                    },
                    "confirm": confirm_list(confirm),
                }),
            }).collect::<Vec<_>>(),
        }),
    }
}

/// What every setup page may offer for this disk (0.3 disk rules), or
/// `None` when the scan's greyed reason stands. The system disk of a full
/// install is not chosen yet here; the screen asks again with it set.
fn offers(a: &Assessed, ctx: &Context) -> Option<Value> {
    use alp_hw::inspect::blockdev::{roles_if_archive_destroyed, roles_if_os_deleted};
    use disk_rules::{Action, Loss, Mode, Offer, Step, offer};
    let f = disk_rules::facts(a, ctx)?;
    // Deleting an old archive, Windows, macOS or an old ALP-OS is offered only when the
    // installer would then take the disk for what this page asks.
    let takes = |s, roles: &[Role]| {
        roles.iter().any(|r| match s {
            Step::SystemDisk => matches!(r, Role::System | Role::SystemAndData),
            Step::ArchiveDisk => *r == Role::Data,
        })
    };
    let destroyed = roles_if_archive_destroyed(&a.disk, ctx);
    let os_deleted = roles_if_os_deleted(&a.disk, ctx).unwrap_or_default();
    let offer = |m, s, f| {
        let mut o = offer(m, s, f);
        if let Offer::Pick { actions, .. } = &mut o {
            actions.retain(|a| match a {
                Action::DestroyArchive { .. } => takes(s, &destroyed),
                Action::Delete {
                    loss: Loss::Os(_) | Loss::AlpOs,
                    ..
                } => takes(s, &os_deleted),
                _ => true,
            });
            if actions.is_empty() {
                return Offer::Hidden;
            }
        }
        o
    };
    Some(json!({
        "full_system": offer_json(&offer(Mode::Full, Step::SystemDisk, f)),
        "full_archive": offer_json(&offer(Mode::Full, Step::ArchiveDisk, f)),
        "live_archive": offer_json(&offer(Mode::LiveArchive, Step::ArchiveDisk, f)),
        "portable": offer_json(&offer(Mode::LivePortable, Step::ArchiveDisk, f)),
        "restore": offer_json(&offer(Mode::Restore, Step::ArchiveDisk, f)),
    }))
}

/// Why a disk of the archive that is open cannot be used.
const THIS_ARCHIVE: &str = "this_archive";

/// A disk of the archive this ALP-OS has open is shown, and never offered.
fn own_offers(d: &Disk) -> Option<Value> {
    let locked = json!({"show": "locked", "why": THIS_ARCHIVE});
    d.own_archive.then(|| {
        json!({
            "full_system": locked,
            "full_archive": locked,
            "live_archive": locked,
            "portable": {"show": "hidden"},
            "restore": {"show": "hidden"},
        })
    })
}

/// Every connected disk, usable or not. A disk that cannot be used carries
/// the reason's translation key and English text; the screen greys it out.
pub fn disks(list: &[Assessed], ctx: &Context) -> Value {
    let every: Vec<_> = list.iter().map(|a| &a.disk).collect();
    let disks: Vec<Value> = list
        .iter()
        .map(|a| {
            let d = &a.disk;
            let mut v = json!({
                "name": d.name,
                "model": d.model,
                "size_bytes": d.size_bytes,
                "size": size_text(d.size_bytes),
                "transport": transport(d.transport),
                // The row's first word, and whether the archive's long-term
                // copy is recommended there (hard disks only).
                "kind": d.kind(),
                "long_term": d.long_term(),
                "medium_out": d.medium_out,
                "plugged": d.plugged,
                // Built into the computer (not removable, not USB or a
                // memory card): the same test as the disk rules.
                "internal": d.is_internal(),
                // Nothing at all is on it: no system that runs on this
                // computer knows a volume there.
                "bare": d.table.is_empty()
                    && d.fstype.is_empty()
                    && d.partitions.is_empty()
                    && matches!(&a.verdict, Verdict::Usable { contents: Contents::Empty, .. }),
                // Of the archive this ALP-OS has open: an installation can
                // keep it, and never erases it.
                "own_archive": d.own_archive,
            });
            // The 0.3 rules (not used by the 0.2.9x screens yet).
            if let Some(o) = own_offers(d).or_else(|| offers(a, ctx)) {
                v["offers"] = o;
            }
            // The warning before it is erased names the archive's other disks.
            v["archive_share"] = archive_share::share_json(&every, d);
            v["serial_end"] = json!(archive_share::serial_if_twin(&every, d));
            match &a.verdict {
                Verdict::Usable { roles, contents: c } => {
                    v["usable"] = json!(true);
                    v["roles"] = json!(roles.iter().map(role).collect::<Vec<_>>());
                    v["contents"] = contents(c);
                }
                Verdict::NotUsable(r) => {
                    v["usable"] = json!(false);
                    v["reason"] = match d.own_archive {
                        true => json!({"key": THIS_ARCHIVE, "text": "Your ALP-Archive is on it."}),
                        false => json!({"key": r.key(), "text": r.text()}),
                    };
                    // An old archive disk: the screen offers "open it
                    // again" (never erase) when this is true.
                    let reopen = alp_hw::inspect::blockdev::reopenable(d);
                    v["reopenable"] = json!(reopen);
                    // Its members are encrypted: it opens only with its
                    // keys (the stick cannot restore it yet, ADR 0041).
                    v["old_encrypted"] = json!(alp_hw::inspect::blockdev::reopenable_encrypted(d));
                    // Disks that may hold the rest of it: with ALP-OS put
                    // on one of them, this one is not offered to restore.
                    if reopen {
                        v["same_archive"] = json!(
                            list.iter()
                                .map(|o| &o.disk)
                                .filter(|o| o.name != d.name && maybe_one_archive(o, d))
                                .map(|o| &o.name)
                                .collect::<Vec<_>>()
                        );
                    }
                }
            }
            v
        })
        .collect();
    json!({ "disks": disks, "best": best(list, ctx) })
}

/// "Find the best option for me" (0.3 S5): the advice for both answers
/// to "Keep the other system?" (`keep_os` is used only when the disk
/// inside has one).
fn best(list: &[Assessed], ctx: &Context) -> Value {
    use alp_hw::inspect::best_option::{Advice, Choice, advise, seen};
    let choice = |c: &Choice| {
        json!({
            "way": c.way.key(),
            "system": c.system,
            "archive": c.archive,
            "deletes": c.deletes,
        })
    };
    let advice = |a: &Advice| {
        json!({
            "main": a.main.iter().map(choice).collect::<Vec<_>>(),
            "small": a.small.as_ref().map(choice),
        })
    };
    let s = seen(list, ctx);
    json!({
        "advice": advice(&advise(&s, None)),
        "keep_os": advice(&advise(&s, Some(true))),
    })
}

/// A plan, for the confirm screen: what is erased (with what is on it
/// now), the protection, the estimated space, and whether the strong
/// warning and the slide are needed.
pub fn plan(p: &InstallPlan) -> Value {
    json!({
        "erases": p.erases.iter().map(|e| json!({
            "name": e.disk,
            "model": e.model,
            "size_bytes": e.size_bytes,
            "plugged": e.plugged,
            "size": size_text(e.size_bytes),
            "contents": contents(&e.contents),
        })).collect::<Vec<_>>(),
        "strong_warning": p.needs_strong_warning(),
        // Old archive disks opened again with the recovery words at the
        // first start; never erased.
        "reopen": p.choice.reopen_disks,
        // "choose": the photos disks are chosen at the first start, after
        // the password (ADR 0032); "pool" is then null.
        "archive": if p.pool.is_some() { "now" } else { "choose" },
        // The disk ALPArchive runs from keeps the photos ("this disk", first
        // start only).
        "this_disk": p.steps.iter().any(|s| matches!(s, crate::plan::Step::UseSystemData { .. })),
        "pool": p.pool.as_ref().map(|pool| json!({
            "members": pool.members,
            "data_profile": profile(pool.data_profile),
            "metadata_profile": profile(pool.metadata_profile),
            "usable_bytes": pool.usable_bytes,
            "usable": size_text(pool.usable_bytes),
            "protection": match pool.protection {
                alp_hw::Protection::None => "none",
                alp_hw::Protection::BitRotOnly => "bit_rot_only",
                alp_hw::Protection::DiskFailure => "disk_failure",
            },
        })),
    })
}

fn identity(i: &crate::exec::Identity) -> String {
    let serial = i.serial.as_deref().unwrap_or("");
    format!("{}|{}|{serial}|{}", i.name, i.by_id, i.size_bytes)
}

/// What the person saw on the Confirm page, as one digest: the plan's JSON
/// (the disks erased, what is on them now, the pool) and the identity of
/// every disk it erases or opens again (by-id name, serial, size; of an old
/// archive also which one it is). `plan` prints it,
/// `install` must be given the same one and recomputes it from its own
/// fresh discovery right before writing, so a disk swapped, filled or
/// changed after the person confirmed is refused (ALP-INST-401). Not a
/// secret: SHA3-256 hex.
pub fn confirm_token(p: &InstallPlan, ids: &[crate::exec::Identity]) -> String {
    use sha3::{Digest, Sha3_256};
    let mut h = Sha3_256::new();
    h.update(b"alp-installer-confirm-v1\n");
    h.update(plan(p).to_string().as_bytes());
    for e in &p.erases {
        h.update(b"\n");
        match ids.iter().find(|i| i.name == e.disk) {
            Some(i) => h.update(identity(i).as_bytes()),
            None => h.update(format!("{}|unknown", e.disk).as_bytes()),
        }
    }
    for name in &p.choice.reopen_disks {
        h.update(b"\nreopen|");
        if let Some(i) = ids.iter().find(|i| i.name == *name) {
            h.update(identity(i).as_bytes());
        }
        let disk = p.discovery.iter().find(|a| a.disk.name == *name);
        for part in disk.iter().flat_map(|a| &a.disk.partitions) {
            h.update(format!("|{}|{}", part.fs_uuid, part.partuuid).as_bytes());
        }
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{Choice, MIN_DATA_DISK_BYTES, ProfileChoice, StartPath};
    use alp_hw::inspect::blockdev::{Context, Limits, discover};

    const GB: u64 = 1_000_000_000;

    fn ctx() -> Context<'static> {
        Context {
            delete_os: &[],
            destroy_archive: &[],
            ours: alp_hw::inspect::blockdev::Ours::default(),
            boot_disk: Some("sdc"),
            sd_cards: &[],
            limits: Limits {
                system_and_data_bytes: 64 * GB,
                system_bytes: 32 * GB,
                data_bytes: MIN_DATA_DISK_BYTES,
            },
        }
    }

    fn home() -> Vec<Assessed> {
        discover(include_str!("../tests/fixtures/lsblk/home.json"), &ctx()).expect("fixture parses")
    }

    fn by_name<'a>(v: &'a Value, name: &str) -> &'a Value {
        v["disks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == name)
            .unwrap()
    }

    #[test]
    fn a_disk_of_the_open_archive_is_shown_and_never_offered() {
        let mut l = home();
        for a in l.iter_mut().filter(|a| a.disk.name == "sda") {
            a.disk.own_archive = true;
            a.verdict = Verdict::NotUsable(alp_hw::inspect::blockdev::Reason::InUse);
        }
        let v = disks(&l, &ctx());
        let d = by_name(&v, "sda");
        assert_eq!(d["own_archive"], true);
        assert_eq!(d["reason"]["key"], THIS_ARCHIVE);
        for page in ["full_system", "full_archive", "live_archive"] {
            let want = json!({"show": "locked", "why": THIS_ARCHIVE});
            assert_eq!(d["offers"][page], want, "{page}");
        }
        assert_eq!(by_name(&v, "sdb")["own_archive"], false);
    }

    /// Only a disk with no volume at all: Windows may still hold one that is
    /// empty (ADR 0046).
    #[test]
    fn a_bare_disk_has_no_volume() {
        let v = disks(&home(), &ctx());
        let bare = |n: &str| by_name(&v, n)["bare"].clone();
        assert_eq!(bare("sda"), true);
        assert_eq!(bare("nvme0n1"), false);
        assert_eq!(bare("sdb"), false);
        let mut l = home();
        for a in l.iter_mut().filter(|a| a.disk.name == "sda") {
            a.disk.table = "gpt".into();
        }
        assert_eq!(by_name(&disks(&l, &ctx()), "sda")["bare"], false);
    }

    /// The 0.3 offers on the home fixture: Windows laptop disk (nvme0n1),
    /// empty internal (sda), internal with files (sdb), start stick (sdc),
    /// empty USB (sdd) and empty internal (sde).
    #[test]
    fn offers_follow_the_0_3_disk_rules() {
        let v = disks(&home(), &ctx());
        let o = |name: &str, page: &str| by_name(&v, name)["offers"][page].clone();
        let acts = |x: &Value| -> Vec<String> {
            x["actions"]
                .as_array()
                .map(|a| a.iter().map(|a| a["do"].as_str().unwrap().into()).collect())
                .unwrap_or_default()
        };
        // Windows on the laptop's own disk: deleted for ALP-OS or for the
        // archive, with the full wizard and the red bubble.
        let w = o("nvme0n1", "full_system");
        assert_eq!(acts(&w), ["delete"]);
        assert_eq!(w["caution"], "windows");
        assert_eq!(w["actions"][0]["loss"], "windows");
        assert_eq!(
            w["actions"][0]["confirm"],
            json!(["popup", "stop", "last_chance"])
        );
        assert_eq!(o("nvme0n1", "full_archive"), w);
        // Live: the extra "starts only from the stick" screen first.
        assert_eq!(
            o("nvme0n1", "live_archive")["actions"][0]["confirm"][0],
            "live_stick_only"
        );
        // Portable: a folder next to Windows, never a delete.
        assert_eq!(acts(&o("nvme0n1", "portable")), ["folder"]);
        // Empty disks are used as they are.
        for d in ["sda", "sdd", "sde"] {
            assert_eq!(acts(&o(d, "full_archive")), ["use"], "{d}");
        }
        // Never for ALP-OS when plugged in from outside: plans refuse it.
        assert_eq!(o("sdd", "full_system")["show"], "hidden");
        // Files: delete with the wizard, or a folder in Portable.
        assert_eq!(acts(&o("sdb", "full_archive")), ["delete"]);
        assert_eq!(acts(&o("sdb", "portable")), ["folder"]);
        // The stick is never offered.
        for page in [
            "full_system",
            "full_archive",
            "live_archive",
            "portable",
            "restore",
        ] {
            assert_eq!(o("sdc", page)["why"], "start_stick", "{page}");
        }
        // Restore lists only old archives.
        assert_eq!(o("sda", "restore")["show"], "hidden");
    }

    #[test]
    fn an_old_archive_names_the_disks_that_may_hold_the_rest_of_it() {
        let old = |name: &str, fs: &str, uuid: &str| {
            json!({"name": name, "type": "disk", "size": 500 * GB, "model": "Old",
                "tran": "sata", "pttype": "gpt", "children": [
                {"name": format!("{name}1"), "type": "part", "size": 499 * GB,
                 "pttype": "gpt", "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4",
                 "partlabel": "alp-data", "fstype": fs, "label": "alp-pool",
                 "uuid": uuid, "mountpoints": [null]}]})
        };
        let list = json!({"blockdevices": [old("sda", "btrfs", "AA"), old("sdb", "btrfs", "aa"),
            old("sdd", "btrfs", "bb"), old("sde", "crypto_LUKS", "cc")]});
        let v = disks(&discover(&list.to_string(), &ctx()).unwrap(), &ctx());
        let same = |name: &str| by_name(&v, name)["same_archive"].clone();
        assert_eq!(same("sda"), json!(["sdb", "sde"]));
        assert_eq!(same("sdb"), json!(["sda", "sde"]));
        assert_eq!(same("sdd"), json!(["sde"]));
        assert_eq!(same("sde"), json!(["sda", "sdb", "sdd"]));
        // The warning before one is erased names only what is certain.
        let share = |name: &str| by_name(&v, name)["archive_share"].clone();
        let other = json!([{"name": "sdb", "model": "Old", "size": "500 GB", "serial_end": ""}]);
        assert_eq!(
            share("sda"),
            json!({"disks": null, "others": other, "sure": true})
        );
        assert_eq!(share("sdd"), json!(null));
        assert_eq!(share("sde"), json!(null));
        // No serial number was read, so none is promised.
        assert_eq!(by_name(&v, "sda")["serial_end"], json!(""));
    }

    /// An old ALP-Archive never blocks a disk inside the computer (owner
    /// 2026-12-30): it can be destroyed for ALP-OS or for a new archive.
    /// ALP-OS never goes on a disk plugged in from outside.
    #[test]
    fn an_old_archive_can_be_destroyed_for_alp_os_and_for_a_new_archive() {
        let old = |name: &str, tran: &str| {
            json!({"name": name, "type": "disk", "size": 500 * GB, "model": "Old",
                "tran": tran, "pttype": "gpt", "children": [
                {"name": format!("{name}1"), "type": "part", "size": 499 * GB,
                 "pttype": "gpt", "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4",
                 "partlabel": "alp-data", "fstype": "btrfs", "label": "alp-pool",
                 "mountpoints": [null]}]})
        };
        let list = json!({"blockdevices": [old("sda", "sata"), old("sdb", "usb")]});
        let v = disks(&discover(&list.to_string(), &ctx()).unwrap(), &ctx());
        let acts = |name: &str, page: &str| -> Vec<String> {
            by_name(&v, name)["offers"][page]["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| {
                    let last = a["confirm"].as_array().and_then(|c| c.last().cloned());
                    assert!(a["do"] == "restore" || last == Some(json!("popup")));
                    a["do"].as_str().unwrap().into()
                })
                .collect()
        };
        assert_eq!(acts("sda", "full_system"), ["destroy"]);
        assert_eq!(acts("sdb", "full_system"), [""; 0]);
        for d in ["sda", "sdb"] {
            assert_eq!(acts(d, "full_archive"), ["restore", "destroy"], "{d}");
        }
    }

    /// An old ALP-OS is offered like Windows (owner 2026-12-30), but never
    /// the one that runs, nor while it is not known which one runs.
    #[test]
    fn an_old_alp_os_is_offered_unless_it_is_the_running_one() {
        let text = include_str!("../../alp-hw/tests/fixtures/lsblk/alp.json");
        let offers = |boot| {
            let c = Context {
                boot_disk: boot,
                ..ctx()
            };
            by_name(&disks(&discover(text, &c).unwrap(), &c), "sda")["offers"].clone()
        };
        let o = offers(Some("sdc"));
        for page in ["full_system", "full_archive", "live_archive"] {
            assert_eq!(o[page]["actions"][0]["loss"], "alp_os", "{page}");
            assert!(o[page].to_string().contains("last_chance"), "{page}");
        }
        assert_eq!(offers(Some("sda"))["full_archive"]["why"], "start_stick");
        assert!(offers(None).is_null());
    }

    /// Linux is offered like Windows: by its name, and with all three
    /// warnings (review R06).
    #[test]
    fn linux_is_offered_by_name_with_all_warnings() {
        let pc = r#"{"blockdevices":[
            {"name":"sdc","type":"disk","size":32000000000,"tran":"usb","rm":true,
             "pttype":"gpt","children":[]},
            {"name":"sda","type":"disk","size":500107862016,"tran":"sata","pttype":"gpt",
             "children":[{"name":"sda1","type":"part","size":500000000000,"fstype":"ext4",
             "pttype":"gpt","parttype":"4f68bce3-e8cd-4db1-96e7-fbcaf984b709"}]}]}"#;
        let o = by_name(&disks(&discover(pc, &ctx()).unwrap(), &ctx()), "sda")["offers"].clone();
        for page in ["full_system", "full_archive", "live_archive"] {
            assert_eq!(o[page]["caution"], "linux", "{page}");
            let a = &o[page]["actions"][0];
            assert_eq!(a["loss"], "linux", "{page}");
            let c = a["confirm"].as_array().unwrap();
            let three = [json!("popup"), json!("stop"), json!("last_chance")];
            assert!(c.ends_with(&three), "{page}: {c:?}");
        }
    }

    /// A Windows disk the installer would refuse anyway (here: too small)
    /// is never offered for delete; it keeps its greyed reason.
    #[test]
    fn no_delete_offer_for_a_windows_disk_the_installer_would_refuse() {
        let big = Context {
            limits: Limits {
                system_and_data_bytes: 1_000_000 * GB,
                system_bytes: 1_000_000 * GB,
                data_bytes: 1_000_000 * GB,
            },
            ..ctx()
        };
        let list = discover(include_str!("../tests/fixtures/lsblk/home.json"), &big).unwrap();
        let v = disks(&list, &big);
        let win = by_name(&v, "nvme0n1");
        assert_eq!(win["reason"]["key"], "holds_windows");
        assert!(win.get("offers").is_none(), "{win}");
    }

    /// A disk with encrypted Linux: offered with a warning, then
    /// planned and erased like a disk with files.
    #[test]
    fn an_encrypted_linux_disk_is_offered_with_a_warning_and_planned() {
        let text = include_str!("../../alp-hw/tests/fixtures/lsblk/others.json");
        let c = Context {
            boot_disk: Some("sdz"),
            ..ctx()
        };
        let list = discover(text, &c).unwrap();
        let offer = by_name(&disks(&list, &c), "sdd")["offers"].to_string();
        assert!(offer.contains(r#""loss":"encrypted""#), "{offer}");
        assert!(offer.contains(r#"["popup"]"#), "{offer}");
        let p = crate::plan::plan(
            &list,
            &Choice {
                path: StartPath::InstallTo {
                    system_disk: "sdd".into(),
                },
                data_disks: Vec::new(),
                profile: ProfileChoice::Auto,
                reopen_disks: Vec::new(),
                archive_later: false,
            },
        )
        .unwrap();
        assert_eq!(p.erases[0].disk, "sdd");
        assert!(p.needs_strong_warning());
        // Beside Windows it is not offered: the Windows warning would not
        // say that there is more.
        let both = include_str!("../tests/fixtures/lsblk/home.json").replacen(
            "\"Microsoft reserved partition\", \"partflags\": null,\n             \"fstype\": null",
            "\"Microsoft reserved partition\", \"partflags\": null,\n             \"fstype\": \"crypto_LUKS\"",
            1,
        );
        assert!(both.contains("crypto_LUKS"));
        let v = disks(&discover(&both, &ctx()).unwrap(), &ctx());
        let win = by_name(&v, "nvme0n1");
        assert_eq!(win["reason"]["key"], "holds_windows");
        assert!(win.get("offers").is_none(), "{win}");
    }

    /// Home fixture: Windows SSD inside, empty internal disks, start stick
    /// sdc: full install first (ALP-OS on the disk inside, photos on the
    /// second disk inside), Windows deleted only in the wizard.
    #[test]
    fn best_option_on_the_home_fixture() {
        let v = disks(&home(), &ctx());
        let main = &v["best"]["advice"]["main"];
        assert_eq!(main[0]["way"], "full");
        assert_eq!(main[0]["system"], "nvme0n1");
        assert_eq!(main[0]["deletes"], "nvme0n1");
        assert_eq!(main[1]["way"], "internal");
        assert_eq!(v["best"]["advice"]["small"]["way"], "live");
        assert_eq!(v["best"]["keep_os"]["main"][0]["way"], "live");
        assert!(v["best"]["keep_os"]["small"].is_null());
    }

    #[test]
    fn every_disk_is_listed_with_a_reason_when_greyed() {
        let v = disks(&home(), &ctx());
        assert_eq!(v["disks"].as_array().unwrap().len(), home().len());
        let win = by_name(&v, "nvme0n1");
        assert_eq!(win["usable"], false);
        assert_eq!(win["reason"]["key"], "holds_windows");
        assert!(win["reason"]["text"].as_str().unwrap().contains("Windows"));
        assert_eq!(by_name(&v, "sdc")["reason"]["key"], "boot_stick");
        let files = by_name(&v, "sdb");
        assert_eq!(files["usable"], true);
        assert!(!files["contents"].as_array().unwrap().is_empty());
        assert_eq!(by_name(&v, "sda")["contents"], json!([]));
    }

    #[test]
    fn a_plan_names_what_it_erases() {
        let p = crate::plan::plan(
            &home(),
            &Choice {
                path: StartPath::InstallTo {
                    system_disk: "sda".into(),
                },
                data_disks: vec!["sdb".into(), "sde".into()],
                profile: ProfileChoice::Auto,
                reopen_disks: Vec::new(),
                archive_later: false,
            },
        )
        .unwrap();
        let v = plan(&p);
        let names: Vec<&str> = v["erases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["sda", "sdb", "sde"]);
        assert_eq!(v["strong_warning"], true);
        assert_eq!(v["pool"]["data_profile"], "raid1");
        assert_eq!(v["pool"]["protection"], "disk_failure");
        assert_eq!(v["archive"], "now");
        assert_eq!(v["this_disk"], false);
    }

    #[test]
    fn a_plan_can_leave_the_photos_disks_for_later() {
        let p = crate::plan::plan(
            &home(),
            &Choice {
                path: StartPath::InstallTo {
                    system_disk: "sda".into(),
                },
                data_disks: Vec::new(),
                profile: ProfileChoice::Auto,
                reopen_disks: Vec::new(),
                archive_later: true,
            },
        )
        .unwrap();
        let v = plan(&p);
        assert_eq!(v["archive"], "choose");
        assert_eq!(v["pool"], Value::Null);
        assert_eq!(v["erases"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn the_confirm_token_follows_disks_and_contents() {
        use crate::exec::Identity;
        let choice = Choice {
            path: StartPath::InstallTo {
                system_disk: "sda".into(),
            },
            data_disks: vec!["sdb".into(), "sde".into()],
            profile: ProfileChoice::Auto,
            reopen_disks: Vec::new(),
            archive_later: false,
        };
        let p = crate::plan::plan(&home(), &choice).unwrap();
        let ids: Vec<Identity> = ["sda", "sdb", "sde"]
            .iter()
            .map(|n| Identity {
                name: n.to_string(),
                by_id: format!("ata-DISK_{n}"),
                serial: Some(format!("S{n}")),
                size_bytes: 1,
            })
            .collect();
        let t = confirm_token(&p, &ids);
        assert_eq!(t.len(), 64);
        assert_eq!(t, confirm_token(&p, &ids), "stable");
        // Another disk under the same kernel name (swapped in meanwhile).
        let mut swapped = ids.clone();
        swapped[1].serial = Some("OTHER".into());
        assert_ne!(t, confirm_token(&p, &swapped));
        // Same disk, different contents now.
        let mut disks = home();
        let sdb = disks.iter_mut().find(|d| d.disk.name == "sdb").unwrap();
        sdb.disk.size_bytes += 1;
        let p2 = crate::plan::plan(&disks, &choice).unwrap();
        assert_ne!(t, confirm_token(&p2, &ids));
        // R06-5: its twin (same name, model, size and contents) has another
        // number of the kernel.
        let mut disks = home();
        let sdb = disks.iter_mut().find(|d| d.disk.name == "sdb").unwrap();
        sdb.disk.plugged = "77".into();
        let p2 = crate::plan::plan(&disks, &choice).unwrap();
        assert_eq!(plan(&p2)["erases"][1]["plugged"], "77");
        assert_ne!(t, confirm_token(&p2, &ids));
        // The same size, and only what is on it changed.
        let mut disks = home();
        let sdb = disks.iter_mut().find(|d| d.disk.name == "sdb").unwrap();
        let Verdict::Usable { contents, .. } = &mut sdb.verdict else {
            panic!("sdb is usable");
        };
        let other = Contents::Files(vec!["ext4 \"Other\" (1 GB)".into()]);
        assert_ne!(*contents, other);
        *contents = other;
        let p2 = crate::plan::plan(&disks, &choice).unwrap();
        assert_ne!(t, confirm_token(&p2, &ids));
    }

    #[test]
    fn the_confirm_token_follows_the_archive_that_is_opened_again() {
        use crate::exec::Identity;
        let choice = Choice {
            path: StartPath::InstallTo {
                system_disk: "sda".into(),
            },
            data_disks: Vec::new(),
            profile: ProfileChoice::Auto,
            reopen_disks: vec!["sde".into()],
            archive_later: false,
        };
        let id = |name: &str, serial: &str| Identity {
            name: name.into(),
            by_id: format!("ata-DISK_{name}"),
            serial: Some(serial.into()),
            size_bytes: 1,
        };
        let now = [id("sda", "A"), id("sde", "E")];
        let mut p = crate::plan::plan(&crate::plan::tests::with_archive(), &choice).unwrap();
        let t = confirm_token(&p, &now);
        // Another disk, and another archive on a disk that says the same.
        assert_ne!(t, confirm_token(&p, &[id("sda", "A"), id("sde", "F")]));
        for a in p.discovery.iter_mut().filter(|a| a.disk.name == "sde") {
            a.disk.partitions[0].fs_uuid = "other".into();
        }
        assert_ne!(t, confirm_token(&p, &now));
    }
}
