// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which phone a photo of the gallery came from (ADR 0077).
//!
//! A camera photo names its phone. A screenshot or a photo from a chat names
//! none, and the photo service does not keep who sent it. So nginx tells alpd
//! of every upload as it begins (who sends) and writes when it ended (how
//! large, when); when the gallery's list is read, a photo that was made in
//! that moment and has that size is that phone's.
//!
//! What cannot be told that way is never guessed: it stands in "Other files"
//! until the person says where it belongs. Only its place on the Files page
//! changes, never the photo.
//!
//! All of it is beside the gallery's list in the index, one line for each
//! thing learned or said; a later line wins.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::gallerylist::{Asset, Stamp};
use crate::import::{unword, word};
use crate::layout;

/// Photos nobody knows the phone of (demo 0.42).
pub const OTHER_FILES: &str = "Other files";
/// The folders for photos that name no phone, by their file name.
pub const FOLDERS: [&str; 3] = ["Screenshots", "WhatsApp", "Other"];
/// Written by nginx at the end of every upload:
/// `<request id> <length> <unix time.ms> <status>`. No address, no name.
const LOG: &str = "/run/alp/uploads.log";
/// Beyond this it is emptied, once all of it was read.
const LOG_MOST: u64 = 1 << 20;
/// An upload is as large as its photo and a little more: the form around it
/// (the app's fields, the name, a line of its metadata).
const FORM: std::ops::RangeInclusive<u64> = 200..=6_000;
/// The photo service makes the photo's entry just before its answer.
const BEFORE_END: u64 = 60;
const AFTER_END: u64 = 3;
/// Uploads under way at most, and how long one may take.
const MOST_PENDING: usize = 2000;
const LONGEST: Duration = Duration::from_secs(24 * 3600);
/// Uploads stay noted this long after the list was read, as the list reads
/// the last minutes again.
const KEEP_SENT: u64 = 24 * 3600;
/// Letters of a tag or a folder of one's own.
pub const NAME_MOST: usize = 40;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The folder of a photo that names no phone, from its file name.
pub fn folder_of(name: &str) -> &'static str {
    let low = name.to_lowercase();
    if low.starts_with("screenshot") || low.starts_with("screen shot") {
        return FOLDERS[0];
    }
    // IMG-20261219-WA0003.jpg, VID-20261219-WA0003.mp4.
    let mut parts = low.split('-');
    let day = |s: &str| s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit());
    let chat = matches!(parts.next(), Some("img" | "vid"))
        && parts.next().is_some_and(day)
        && parts.next().is_some_and(|s| {
            s.strip_prefix("wa")
                .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
        });
    // As it names a file it saves on a computer or exports.
    if chat || low.starts_with("whatsapp image ") || low.starts_with("whatsapp video ") {
        return FOLDERS[1];
    }
    // Names an app gives to what it saves: only those no other program uses.
    // Most say so themselves; WeChat's are mmexport and wx_camera.
    let digits = |s: &str, n: usize| s.len() >= n && s.bytes().take(n).all(|b| b.is_ascii_digit());
    let after = |start: &str, n: usize| low.strip_prefix(start).is_some_and(|r| digits(r, n));
    // photo_2026-12-20_18-22-10.jpg
    let telegram = ["photo_", "video_"].iter().any(|s| {
        low.strip_prefix(s).is_some_and(|r| {
            let form = r.get(..19).unwrap_or_default().bytes();
            form.len() == 19
                && form.enumerate().all(|(i, b)| match i {
                    4 | 7 | 13 | 16 => b == b'-',
                    10 => b == b'_',
                    _ => b.is_ascii_digit(),
                })
        })
    });
    if telegram || low.starts_with("telegram") {
        "Telegram"
    } else if low.starts_with("mmexport") || after("wx_camera_", 13) {
        "WeChat"
    } else if low.starts_with("kakaotalk_") {
        "KakaoTalk"
    } else if low.starts_with("line_album_") || after("line_", 13) {
        "LINE"
    } else if low.starts_with("viber_") || low.starts_with("viber image ") {
        "Viber"
    } else if after("signal-", 4) {
        "Signal"
    } else if after("received_", 10) {
        "Messenger"
    } else if after("fb_img_", 10) {
        "Facebook"
    } else {
        FOLDERS[2]
    }
}

/// An imported file has no id of the photo service: what its notes are under
/// instead. It does not tell the name of the file.
pub fn id_of(at: &Path) -> String {
    use bitcoin_hashes::{Hash, sha256};
    use std::os::unix::ffi::OsStrExt;
    let mut h = sha256::Hash::hash(at.as_os_str().as_bytes()).to_string();
    h.truncate(32);
    h
}

fn say(t: &str) -> String {
    match t {
        "" | "." | ".." => "?".into(),
        t => word(Path::new(&t.replace('/', " "))),
    }
}

fn unsay(t: &str) -> Option<String> {
    unword(t).map(|p| p.to_string_lossy().into_owned())
}

/// A photo service's id as a number: half the memory of its letters.
pub fn number(id: &str) -> Option<u128> {
    let hex: String = id.chars().filter(|c| *c != '-').collect();
    (hex.len() == 32)
        .then(|| u128::from_str_radix(&hex, 16).ok())
        .flatten()
}

/// The id of that number, as the photo service writes it.
pub fn text(id: u128) -> String {
    let h = format!("{id:032x}");
    [&h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]].join("-")
}

/// The files of it.
#[derive(Clone)]
pub struct Notes {
    /// Uploads that ended: `<unix time> <length> <phone>`.
    sent: PathBuf,
    /// `s <id> <phone>` learned; `m <id> <phone> <folder>` said by the
    /// person, `x <id>` taken back.
    whose: PathBuf,
    /// `t <id> <tag>` and `u <id> <tag>` (taken off).
    tags: PathBuf,
    /// The names of phones and models (JSON): see [`Names`].
    names: PathBuf,
}

/// What is known of the phones' names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Names {
    /// Since when uploads are noted; photos from before are `only`'s.
    since: u64,
    /// The one phone that was ever connected at that time.
    only: Option<String>,
    /// A phone as it calls itself ("Pixel 8"): how many of its photos name
    /// which model ("Google Pixel 8").
    votes: BTreeMap<String, BTreeMap<String, u64>>,
    /// Every make and model the gallery's photos name.
    models: BTreeSet<String>,
}

impl Names {
    fn read(at: &Path) -> Option<Self> {
        let v: Value = serde_json::from_slice(&fs::read(at).ok()?).ok()?;
        Some(Self {
            since: v["since"].as_u64()?,
            only: v["only"].as_str().map(str::to_string),
            votes: serde_json::from_value(v["votes"].clone()).unwrap_or_default(),
            models: serde_json::from_value(v["models"].clone()).unwrap_or_default(),
        })
    }

    fn write(&self, at: &Path) -> std::io::Result<()> {
        let v = json!({"since": self.since, "only": self.only,
                       "votes": self.votes, "models": self.models});
        let new = at.with_extension("new");
        let mut f = fs::File::create(&new)?;
        f.write_all(v.to_string().as_bytes())?;
        f.sync_all()?;
        fs::rename(&new, at)
    }

    /// The name of a phone on the Files page: the model most of its own
    /// photos name, so that they all stand in one folder; else a model that
    /// ends with what it calls itself; else that.
    fn folder(&self, phone: &str) -> String {
        if let Some((m, _)) = self
            .votes
            .get(phone)
            .and_then(|v| v.iter().max_by_key(|(m, n)| (**n, std::cmp::Reverse(*m))))
        {
            return m.clone();
        }
        let low = phone.to_lowercase();
        let ends = |m: &&String| {
            let m = m.to_lowercase();
            m == low || m.ends_with(&format!(" {low}"))
        };
        self.models
            .iter()
            .find(ends)
            .cloned()
            .unwrap_or_else(|| phone.to_string())
    }
}

/// One writer at a time.
static WRITES: Mutex<()> = Mutex::new(());

fn append(at: &Path, lines: &str) -> std::io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    let mut f = fs::OpenOptions::new().create(true).append(true).open(at)?;
    // A line cut off by a power cut ends here.
    f.write_all(format!("\n{lines}").as_bytes())?;
    f.sync_all()
}

fn lines(at: &Path) -> impl Iterator<Item = String> {
    use std::io::{BufRead, BufReader};
    fs::File::open(at)
        .ok()
        .map(BufReader::new)
        .into_iter()
        .flat_map(|r| r.lines().map_while(Result::ok))
        .filter(|l| !l.is_empty())
}

/// Every place and tag, as the files say now.
#[derive(Default)]
pub struct Whose {
    words: Vec<String>,
    /// The phone that sent it, as a number of `words`.
    sent: HashMap<u128, u32>,
    /// Phone and folder the person chose.
    moved: HashMap<u128, (u32, u32)>,
    tags: HashMap<u128, Vec<u32>>,
    names: Names,
}

/// Where a photo stands on the Files page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub device: String,
    /// The folder below the device; empty: right in it.
    pub from: String,
    pub tags: Vec<String>,
}

impl Whose {
    fn word(&self, n: u32) -> String {
        self.words[n as usize].clone()
    }

    fn tags(&self, id: u128) -> Vec<String> {
        let t = self.tags.get(&id);
        t.map(|t| t.iter().map(|t| self.word(*t)).collect())
            .unwrap_or_default()
    }

    /// What the person said about an imported file, whose folder on the disk
    /// says `device`.
    pub fn imported(&self, at: &Path, device: String) -> Place {
        let here = Place {
            device,
            ..Place::default()
        };
        // Most archives have nothing said: no file is looked up then.
        if self.moved.is_empty() && self.tags.is_empty() {
            return here;
        }
        let Some(id) = number(&id_of(at)) else {
            return here;
        };
        let tags = self.tags(id);
        match self.moved.get(&id) {
            Some((d, f)) => Place {
                device: self.word(*d),
                from: self.word(*f),
                tags,
            },
            None => Place { tags, ..here },
        }
    }

    pub fn place(&self, a: &Asset) -> Place {
        let word = |n: &u32| self.word(*n);
        let id = number(&a.id).unwrap_or(0);
        let tags = self.tags(id);
        let (device, from) = if let Some((d, f)) = self.moved.get(&id) {
            (word(d), word(f))
        } else if !a.device.is_empty() {
            (a.device.clone(), String::new())
        } else if let Some(p) = self.sent.get(&id) {
            (self.names.folder(&word(p)), folder_of(&a.name).to_string())
        } else {
            (OTHER_FILES.to_string(), String::new())
        };
        Place { device, from, tags }
    }

    /// The folder of a connected phone, by what it calls itself.
    pub fn folder(&self, phone: &str) -> String {
        self.names.folder(phone)
    }

    /// The tags there are, the most used first.
    pub fn all_tags(&self) -> Vec<String> {
        let mut n: HashMap<u32, usize> = HashMap::new();
        for t in self.tags.values().flatten() {
            *n.entry(*t).or_default() += 1;
        }
        let mut v: Vec<(usize, String)> = n
            .into_iter()
            .map(|(t, n)| (n, self.words[t as usize].clone()))
            .collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        v.into_iter().map(|(_, t)| t).collect()
    }
}

type Cached = Option<(PathBuf, Vec<Stamp>, Arc<Whose>)>;
static CACHE: Mutex<Cached> = Mutex::new(None);

/// What the last change was, to take it back.
struct Back {
    number: u64,
    whose: String,
    tags: String,
}
static BACK: Mutex<Option<Back>> = Mutex::new(None);

impl Notes {
    pub fn new(folder: &Path) -> Self {
        Self {
            sent: folder.join("gallery.sent"),
            whose: folder.join("gallery.whose"),
            tags: folder.join("gallery.tags"),
            names: folder.join("gallery.names"),
        }
    }

    pub fn load(&self) -> Arc<Whose> {
        let stamp = self.stamps();
        let mut c = lock(&CACHE);
        if let Some((at, s, w)) = c.as_ref()
            && *at == self.whose
            && *s == stamp
        {
            return w.clone();
        }
        let w = Arc::new(self.read());
        *c = Some((self.whose.clone(), stamp, w.clone()));
        w
    }

    fn read(&self) -> Whose {
        let mut w = Whose {
            names: Names::read(&self.names).unwrap_or_default(),
            ..Whose::default()
        };
        let mut known: HashMap<String, u32> = HashMap::new();
        let mut words = Vec::new();
        let mut num = |t: &str| -> Option<u32> {
            if let Some(n) = known.get(t) {
                return Some(*n);
            }
            let n = u32::try_from(words.len()).ok()?;
            words.push(unsay(t)?);
            known.insert(t.to_string(), n);
            Some(n)
        };
        for l in lines(&self.whose) {
            let v: Vec<&str> = l.split(' ').collect();
            let Some(id) = v.get(1).and_then(|i| number(i)) else {
                continue;
            };
            match v[..] {
                ["s", _, p] => {
                    if let Some(p) = num(p) {
                        w.sent.insert(id, p);
                    }
                }
                ["m", _, d, f] => {
                    if let (Some(d), Some(f)) = (num(d), num(f)) {
                        w.moved.insert(id, (d, f));
                    }
                }
                ["x", _] => {
                    w.moved.remove(&id);
                }
                _ => {}
            }
        }
        for l in lines(&self.tags) {
            let v: Vec<&str> = l.split(' ').collect();
            let [how, id, t] = v[..] else { continue };
            let (Some(id), Some(t)) = (number(id), num(t)) else {
                continue;
            };
            let has = w.tags.entry(id).or_default();
            has.retain(|x| *x != t);
            if how == "t" {
                has.push(t);
            }
        }
        w.tags.retain(|_, t| !t.is_empty());
        w.words = words;
        w
    }

    /// Photos deleted for good, or gone to the Secret folder: nothing of
    /// them stays here.
    pub fn without(&self, gone: &HashSet<String>) -> std::io::Result<()> {
        let _one = lock(&WRITES);
        *lock(&BACK) = None;
        for at in [&self.whose, &self.tags] {
            crate::import::without(at, &|l| {
                l.split(' ').nth(1).is_some_and(|id| gone.contains(id))
            })?;
        }
        Ok(())
    }

    /// Write a change down, and how to take it back.
    fn change(&self, whose: [String; 2], tags: [String; 2]) -> std::io::Result<u64> {
        let _one = lock(&WRITES);
        append(&self.whose, &whose[0])?;
        append(&self.tags, &tags[0])?;
        // Never one that was given before: an old Undo takes nothing back.
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
        *lock(&BACK) = Some(Back {
            number,
            whose: whose[1].clone(),
            tags: tags[1].clone(),
        });
        Ok(number)
    }

    /// These photos stand under `device`, in its folder `from`, from now on.
    /// A number to take it back with.
    pub fn put(&self, ids: &[String], device: &str, from: &str) -> std::io::Result<u64> {
        let before = self.load();
        let (mut now, mut back) = (String::new(), String::new());
        for id in ids {
            now += &format!("m {id} {} {}\n", say(device), say(from));
            back += &match number(id).and_then(|n| before.moved.get(&n)) {
                Some((d, f)) => {
                    let w = |n: &u32| say(&before.words[*n as usize]);
                    format!("m {id} {} {}\n", w(d), w(f))
                }
                None => format!("x {id}\n"),
            };
        }
        self.change([now, back], Default::default())
    }

    /// The files of it now, for who keeps what was made from them.
    pub fn stamps(&self) -> Vec<Stamp> {
        [&self.whose, &self.tags, &self.names]
            .map(|p| Stamp::of(p))
            .to_vec()
    }

    /// Another name for a tag, on every file that has it. Not to be taken
    /// back with [`Self::undo`]: it is given its old name the same way.
    pub fn rename_tag(&self, tag: &str, name: &str) -> std::io::Result<()> {
        let _one = lock(&WRITES);
        *lock(&BACK) = None;
        let (old, new) = (say(tag), say(name));
        crate::import::rewrite(&self.tags, &|l| {
            let w: Vec<&str> = l.split(' ').collect();
            match w[..] {
                [how, id, t] if t == old => Some(Some(format!("{how} {id} {new}"))),
                _ => None,
            }
        })
    }

    /// Give these photos a tag. Those that have it already are left out.
    pub fn tag(&self, ids: &[String], tag: &str) -> std::io::Result<u64> {
        let before = self.load();
        let has = |id: &String| {
            number(id)
                .and_then(|n| before.tags.get(&n))
                .is_some_and(|t| t.iter().any(|t| before.words[*t as usize] == tag))
        };
        let (mut now, mut back) = (String::new(), String::new());
        for id in ids.iter().filter(|id| !has(id)) {
            now += &format!("t {id} {}\n", say(tag));
            back += &format!("u {id} {}\n", say(tag));
        }
        self.change(Default::default(), [now, back])
    }

    /// Take the last change back; `false`: it is not the last one any more.
    pub fn undo(&self, number: u64) -> std::io::Result<bool> {
        let _one = lock(&WRITES);
        let mut b = lock(&BACK);
        let Some(last) = b.as_ref().filter(|b| b.number == number) else {
            return Ok(false);
        };
        append(&self.whose, &last.whose)?;
        append(&self.tags, &last.tags)?;
        *b = None;
        Ok(true)
    }

    /// When the newest upload ended that the photo service took.
    pub fn last_sent(&self) -> Option<u64> {
        lines(&self.sent)
            .filter_map(|l| l.split(' ').next()?.parse().ok())
            .max()
    }

    /// The uploads that ended, for [`Notes::reading`].
    fn uploads(&self) -> Vec<(u64, u64, String)> {
        lines(&self.sent)
            .filter_map(|l| {
                let v: Vec<&str> = l.split(' ').collect();
                let [t, len, phone] = v[..] else { return None };
                Some((t.parse().ok()?, len.parse().ok()?, unsay(phone)?))
            })
            .collect()
    }

    /// Before the gallery's list is read. `phones`: every phone that was
    /// ever connected, asked for only the first time; `None`: that cannot be
    /// told now.
    pub fn reading(&self, phones: &dyn Fn() -> Option<Vec<String>>) -> Reading {
        let began = unix_now();
        let names = Names::read(&self.names);
        let first = names.is_none();
        let names = names.or_else(|| {
            let mut all = phones()?;
            Some(Names {
                since: began,
                only: (all.len() == 1).then(|| all.remove(0)),
                ..Names::default()
            })
        });
        let mut by_length: BTreeMap<u64, Vec<(u64, String)>> = BTreeMap::new();
        for (t, len, phone) in self.uploads() {
            by_length.entry(len).or_default().push((t, phone));
        }
        Reading {
            notes: self.clone(),
            began,
            whole: first && names.is_some(),
            changed: first && names.is_some(),
            decided: names.is_some(),
            names: names.unwrap_or_default(),
            known: self.load().sent.keys().copied().collect(),
            uploads: by_length,
            out: String::new(),
        }
    }
}

/// One reading of the gallery's list: it sees every photo that is read.
pub struct Reading {
    notes: Notes,
    began: u64,
    /// The first time: the whole list must be read, for the photos that
    /// came before uploads were noted.
    pub whole: bool,
    changed: bool,
    decided: bool,
    names: Names,
    known: HashSet<u128>,
    uploads: BTreeMap<u64, Vec<(u64, String)>>,
    out: String,
}

impl Reading {
    /// `created`: when the photo service made its entry.
    pub fn see(&mut self, a: &Asset, created: Option<u64>) {
        if a.at.is_some() || !self.decided {
            return;
        }
        if !a.device.is_empty() && self.names.models.insert(a.device.clone()) {
            self.changed = true;
        }
        let Some(id) = number(&a.id).filter(|n| !self.known.contains(n)) else {
            return;
        };
        let phone = self.sender(a.size, created);
        if !a.device.is_empty() {
            if let Some(p) = phone {
                let v = self.names.votes.entry(p).or_default();
                *v.entry(a.device.clone()).or_default() += 1;
                self.changed = true;
            }
            return;
        }
        let old = || {
            let c = created?;
            self.names.only.clone().filter(|_| c < self.names.since)
        };
        if let Some(p) = phone.or_else(old) {
            self.out += &format!("s {} {}\n", a.id, say(&p));
            self.known.insert(id);
        }
    }

    /// The phone whose upload this was; `None` also when two phones sent
    /// something like it in the same moment.
    fn sender(&self, size: u64, created: Option<u64>) -> Option<String> {
        let c = created?;
        if size == 0 {
            return None;
        }
        let mut found: Option<&String> = None;
        let range = size + FORM.start()..=size + FORM.end();
        for (end, p) in self.uploads.range(range).flat_map(|(_, v)| v) {
            if c > end + AFTER_END || c + BEFORE_END < *end {
                continue;
            }
            if found.is_some_and(|f| f != p) {
                return None;
            }
            found = Some(p);
        }
        found.cloned()
    }

    /// The list was read to its end.
    pub fn done(self) -> std::io::Result<()> {
        let _one = lock(&WRITES);
        append(&self.notes.whose, &self.out)?;
        if self.changed {
            self.names.write(&self.notes.names)?;
        }
        if self.decided {
            // The newest stays, however old: it says when the last backup was.
            let old = self
                .began
                .saturating_sub(KEEP_SENT)
                .min(self.notes.last_sent().unwrap_or(0));
            crate::import::without(&self.notes.sent, &|l| {
                l.split(' ')
                    .next()
                    .and_then(|t| t.parse::<u64>().ok())
                    .is_some_and(|t| t < old)
            })?;
        }
        Ok(())
    }
}

/// Who sends an upload.
pub enum Who {
    /// A paired phone, by its certificate.
    Serial(String),
    /// A phone that signed in without one: the headers it is signed in with,
    /// to ask the photo service whose they are. Never written down.
    Session(Zeroizing<String>),
}

struct Pending {
    who: Arc<Who>,
    began: Instant,
}

struct Uploads {
    pending: BTreeMap<String, Pending>,
    /// How far the log was read.
    at: u64,
    watching: bool,
}
static UPLOADS: Mutex<Uploads> = Mutex::new(Uploads {
    pending: BTreeMap::new(),
    at: 0,
    watching: false,
});

/// An upload begins (`GET phone/sent`, from nginx). `name`: what a [`Who`]
/// is called; `notes`: where to write; both used when uploads end.
pub fn began(id: &str, who: Who, name: fn(&Who) -> Option<String>, notes: fn() -> Notes) {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    let mut u = lock(&UPLOADS);
    if u.pending.len() >= MOST_PENDING {
        let oldest = (u.pending.iter())
            .min_by_key(|(_, p)| p.began)
            .map(|(id, _)| id.clone());
        oldest.and_then(|id| u.pending.remove(&id));
    }
    let p = Pending {
        who: Arc::new(who),
        began: Instant::now(),
    };
    u.pending.insert(id.to_string(), p);
    if !std::mem::replace(&mut u.watching, true) {
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(3));
                look(name, &notes());
                let mut u = lock(&UPLOADS);
                u.pending.retain(|_, p| p.began.elapsed() < LONGEST);
                if u.pending.is_empty() {
                    u.watching = false;
                    break;
                }
            }
        });
    }
}

/// Note the uploads that ended since the last look.
pub fn look(name: fn(&Who) -> Option<String>, notes: &Notes) {
    // Whoever looks second finds what the first one read written down.
    let _one = lock(&ONE);
    ended(Path::new(LOG), name, notes);
}

/// [`look`], but never waiting for another one: that one may be asking the
/// photo service, and whoever is not signed in must not hold up alpd.
pub fn look_if_free(name: fn(&Who) -> Option<String>, notes: &Notes) {
    ended_if_free(Path::new(LOG), name, notes);
}

fn ended_if_free(log: &Path, name: fn(&Who) -> Option<String>, notes: &Notes) {
    use std::sync::TryLockError::{Poisoned, WouldBlock};
    let _one = match ONE.try_lock() {
        Ok(one) => one,
        Err(Poisoned(e)) => e.into_inner(),
        Err(WouldBlock) => return,
    };
    ended(log, name, notes);
}

/// One look at a time.
static ONE: Mutex<()> = Mutex::new(());

/// The whole lines after `at`, at most [`LOG_MOST`] at a time; `at` moves
/// behind them. A line still being written waits. `None`: no more.
fn next_lines(f: &mut fs::File, at: &mut u64) -> Option<String> {
    let mut read = Vec::new();
    f.seek(SeekFrom::Start(*at)).ok()?;
    f.take(LOG_MOST).read_to_end(&mut read).ok()?;
    let whole = match read.iter().rposition(|b| *b == b'\n') {
        Some(n) => n + 1,
        // No line is that long: what stands there is skipped.
        None if read.len() as u64 == LOG_MOST => read.len(),
        None => return None,
    };
    *at += whole as u64;
    read.truncate(whole);
    Some(String::from_utf8_lossy(&read).into_owned())
}

/// Empties the log, if all of it was read: a line may have come since.
fn empty(log: &Path, read: u64) -> bool {
    let all_read = |f: &fs::File| f.metadata().is_ok_and(|m| m.len() == read);
    fs::OpenOptions::new()
        .write(true)
        .open(log)
        .is_ok_and(|f| all_read(&f) && f.set_len(0).is_ok())
}

fn ended(log: &Path, name: fn(&Who) -> Option<String>, notes: &Notes) {
    let mut over: Vec<(String, u64, Arc<Who>)> = Vec::new();
    {
        let mut u = lock(&UPLOADS);
        let Ok(mut f) = fs::File::open(log) else {
            return;
        };
        let size = f.metadata().map_or(0, |m| m.len());
        if size < u.at {
            u.at = 0; // a new one
        }
        while let Some(text) = next_lines(&mut f, &mut u.at) {
            for l in text.lines() {
                let v: Vec<&str> = l.split(' ').collect();
                let [id, len, time, status] = v[..] else {
                    continue;
                };
                let Some(p) = u.pending.remove(id) else {
                    continue;
                };
                // Refused or broken off: only forgotten.
                if !(status.len() == 3 && status.starts_with("20")) {
                    continue;
                }
                let secs = time.split('.').next().unwrap_or_default();
                if let (Ok(len), true) = (len.parse::<u64>(), secs.parse::<u64>().is_ok()) {
                    over.push((secs.to_string(), len, p.who));
                }
            }
        }
        if u.at > LOG_MOST && empty(log, u.at) {
            u.at = 0;
        }
    }
    let mut out = String::new();
    for (time, len, who) in over {
        if let Some(n) = name(&who) {
            out += &format!("{time} {len} {}\n", say(&n));
        }
    }
    let _one = lock(&WRITES);
    if let Err(e) = append(&notes.sent, &out) {
        eprintln!(
            "alpd: files: which phone sent photos was not noted: {}",
            e.kind()
        );
    }
}

/// A sign-in as a key to look it up by; it cannot be made from that again.
pub fn mark(headers: &str) -> String {
    use bitcoin_hashes::{Hash, sha256};
    sha256::Hash::hash(headers.as_bytes()).to_string()
}

/// A name the person typed, for a folder or a tag; `None`: nothing usable.
pub fn own_name(text: &str) -> Option<String> {
    let n: String = layout::clean_name(text, "")
        .chars()
        .take(NAME_MOST)
        .collect();
    let n = n.trim().to_string();
    (!n.is_empty()).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> String {
        format!("00000000-0000-4000-8000-{n:012}")
    }

    fn asset(n: u32, name: &str, size: u64, device: &str) -> Asset {
        Asset {
            id: id(n),
            name: name.into(),
            size,
            day: None,
            device: device.into(),
            at: None,
            store: None,
            live: None,
            favourite: false,
            archived: false,
            shape: crate::filelist::USUAL_SHAPE,
        }
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("alp-whose-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn at(n: &Notes, a: &Asset) -> String {
        let p = n.load().place(a);
        format!("{}/{}", p.device, p.from)
    }

    #[test]
    fn a_large_log_is_read_in_parts_and_emptied_only_when_all_was_read() {
        let d = folder("large-log");
        let log = d.join("uploads.log");
        let line = "aaaa 100 1798148402.0 201\n";
        let text = line.repeat(2 * LOG_MOST as usize / line.len() + 2) + "half a li";
        fs::write(&log, &text).unwrap();
        let (mut f, mut at, mut lines) = (fs::File::open(&log).unwrap(), 0, 0);
        while let Some(t) = next_lines(&mut f, &mut at) {
            assert!(t.len() as u64 <= LOG_MOST);
            assert!(t.lines().all(|l| l == line.trim_end()), "no line is cut");
            lines += t.lines().count();
        }
        assert_eq!(lines, text.lines().count() - 1);
        assert_eq!(at as usize, text.len() - "half a li".len());
        // A line that came since stays.
        assert!(!empty(&log, at));
        assert_eq!(fs::metadata(&log).unwrap().len() as usize, text.len());
        assert!(empty(&log, text.len() as u64));
        assert_eq!(fs::metadata(&log).unwrap().len(), 0);
        // What is no line at all does not stop the reading for ever.
        fs::write(&log, "x".repeat(LOG_MOST as usize) + line).unwrap();
        let (mut f, mut at) = (fs::File::open(&log).unwrap(), 0);
        while next_lines(&mut f, &mut at).is_some() {}
        assert_eq!(at, LOG_MOST + line.len() as u64);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn folders_by_the_name_only() {
        for (name, want) in [
            ("Screenshot_20261220-0912.png", "Screenshots"),
            ("Screenshot 2026-12-20 at 09.12.png", "Screenshots"),
            ("IMG-20261219-WA0003.jpg", "WhatsApp"),
            ("VID-20261219-WA0003.mp4", "WhatsApp"),
            ("WhatsApp Image 2026-12-19 at 10.00.00.jpeg", "WhatsApp"),
            ("IMG-20261219-0003.jpg", "Other"),
            ("IMG_20261219_101502.jpg", "Other"),
            ("wa.jpg", "Other"),
            ("photo_2026-12-20_18-22-10.jpg", "Telegram"),
            ("photo_2026-12-20_18-22-10 (2).jpg", "Telegram"),
            ("photo_of_dad.jpg", "Other"),
            ("photo_2026.jpg", "Other"),
            ("mmexport1451181351065.jpg", "WeChat"),
            ("mmexport673f7593af33172f9497aefc2d94d6c5.jpeg", "WeChat"),
            ("wx_camera_1485320641539.mp4", "WeChat"),
            ("KakaoTalk_20261219_101502.jpg", "KakaoTalk"),
            ("LINE_ALBUM_trip_1.jpg", "LINE"),
            ("line_1766230000000.jpg", "LINE"),
            ("line_drawing.jpg", "Other"),
            ("viber_image_2026-12-19.jpg", "Viber"),
            ("signal-2026-12-19-101502.jpg", "Signal"),
            ("signal-tower.jpg", "Other"),
            ("received_1234567890123.jpeg", "Messenger"),
            ("FB_IMG_1766230000000.jpg", "Facebook"),
            ("", "Other"),
        ] {
            assert_eq!(folder_of(name), want, "{name}");
        }
    }

    #[test]
    fn an_upload_finds_its_photo() {
        let d = folder("upload");
        let n = Notes::new(&d);
        let two = || Some(vec!["Pixel 8".to_string(), "SM-A546B".to_string()]);
        let mut r = n.reading(&two);
        assert!(r.whole, "the first time all is read");
        let since = r.names.since;
        r.see(&asset(1, "a.png", 5000, ""), Some(since - 100));
        r.done().unwrap();
        // Two phones were connected before: nothing is guessed.
        assert_eq!(at(&n, &asset(1, "a.png", 5000, "")), "Other files/");

        let t = since + 1000;
        append(
            &n.sent,
            &format!(
                "{t} 6100 Pixel%208\n{t} 21100 SM-A546B\n{} 50700 Pixel%208\n{t} 70500 Pixel%208\n{t} 70600 SM-A546B\n",
                t + 5
            ),
        )
        .unwrap();
        let mut r = n.reading(&|| panic!("asked only once"));
        assert!(!r.whole);
        let shot = asset(2, "Screenshot_1.png", 5000, "");
        let chat = asset(3, "IMG-20261219-WA0003.jpg", 20_000, "");
        r.see(&shot, Some(t - 1));
        r.see(&chat, Some(t));
        // Taken with the camera: tells the phone's full name.
        r.see(
            &asset(4, "PXL_1.jpg", 50_000, "Google Pixel 8"),
            Some(t + 4),
        );
        // Long before, another size, or two phones at once: not known.
        r.see(&asset(5, "b.png", 5000, ""), Some(t - 3600));
        r.see(&asset(6, "c.png", 7000, ""), Some(t));
        r.see(&asset(7, "d.png", 70_000, ""), Some(t));
        r.see(&asset(8, "e.png", 0, ""), Some(t));
        r.done().unwrap();
        assert_eq!(at(&n, &shot), "Google Pixel 8/Screenshots");
        assert_eq!(at(&n, &chat), "SM-A546B/WhatsApp");
        for k in 5..9 {
            assert_eq!(at(&n, &asset(k, "x.png", 1, "")), "Other files/", "{k}");
        }
        assert_eq!(at(&n, &asset(9, "x.jpg", 1, "Canon")), "Canon/");
        // Noted uploads go once they are old.
        assert_eq!(n.uploads().len(), 5);
        fs::write(
            &n.sent,
            format!("{} 6100 A\n{t} 1 B\n", since - KEEP_SENT - 9),
        )
        .unwrap();
        n.reading(&two).done().unwrap();
        assert_eq!(n.uploads(), [(t, 1, "B".to_string())]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn with_one_phone_the_old_photos_are_its_own() {
        let d = folder("one");
        let n = Notes::new(&d);
        // The photo service cannot say now: asked again the next time.
        let r = n.reading(&|| None);
        assert!(!r.whole);
        r.done().unwrap();
        assert!(!n.names.exists());
        let mut r = n.reading(&|| Some(vec!["Pixel 8".into()]));
        let old = asset(1, "image0.jpeg", 10, "");
        let new = asset(2, "image1.jpeg", 10, "");
        r.see(&old, Some(r.began - 5));
        r.see(&new, Some(r.began + 5));
        r.see(&asset(3, "PXL.jpg", 10, "Google Pixel 8"), Some(1));
        r.done().unwrap();
        assert_eq!(at(&n, &old), "Google Pixel 8/Other");
        assert_eq!(at(&n, &new), "Other files/");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn an_imported_photo_is_moved_and_forgotten() {
        let d = folder("imported");
        let n = Notes::new(&d);
        let at = Path::new("Cameras/Unknown camera/2026/2026-12/IMG-20261219-WA0003.jpg");
        let place = |at: &Path| n.load().imported(at, OTHER_FILES.into());
        assert_eq!(place(at).device, OTHER_FILES);
        let undo = n.put(&[id_of(at)], "Pixel 8", "WhatsApp").unwrap();
        n.tag(&[id_of(at)], "family").unwrap();
        let p = place(at);
        assert_eq!(
            (p.device.as_str(), p.from.as_str(), p.tags.len()),
            ("Pixel 8", "WhatsApp", 1)
        );
        assert_eq!(place(&at.with_file_name("b.jpg")).device, OTHER_FILES);
        assert!(!n.undo(undo).unwrap(), "the tag was the last change");
        // Its name is in none of the notes.
        assert!(!fs::read_to_string(&n.whose).unwrap().contains("WA0003"));
        n.without(&HashSet::from([id_of(at)])).unwrap();
        assert_eq!(place(at).device, OTHER_FILES);
        assert!(!fs::read_to_string(&n.whose).unwrap().contains("Pixel"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn moved_tagged_and_taken_back() {
        let d = folder("move");
        let n = Notes::new(&d);
        let (a, b) = (asset(1, "a.jpg", 1, ""), asset(2, "b.jpg", 1, "Canon"));
        let one = n.put(&[id(1)], "Pixel 8", "Screenshots").unwrap();
        assert_eq!(at(&n, &a), "Pixel 8/Screenshots");
        let two = n.put(&[id(1), id(2)], "Galaxy A54", "Trip % 1").unwrap();
        assert_eq!(at(&n, &a), "Galaxy A54/Trip % 1");
        assert_eq!(at(&n, &b), "Galaxy A54/Trip % 1");
        assert!(!n.undo(one).unwrap(), "only the last change");
        assert!(n.undo(two).unwrap());
        assert!(!n.undo(two).unwrap());
        assert_eq!(at(&n, &a), "Pixel 8/Screenshots");
        assert_eq!(at(&n, &b), "Canon/");

        n.tag(&[id(1)], "Family").unwrap();
        let u = n.tag(&[id(1), id(2)], "Family").unwrap();
        let _ = n.load();
        assert_eq!(n.load().place(&b).tags, ["Family"]);
        assert!(n.undo(u).unwrap());
        assert_eq!(n.load().place(&a).tags, ["Family"], "it had it before");
        assert!(n.load().place(&b).tags.is_empty());
        n.tag(&[id(2)], "Work").unwrap();
        n.tag(&[id(1)], "Work").unwrap();
        assert_eq!(n.load().all_tags(), ["Work", "Family"]);

        // Into the Secret folder: nothing of it stays.
        n.without(&[id(1)].into()).unwrap();
        for f in [&n.whose, &n.tags] {
            assert!(!fs::read_to_string(f).unwrap().contains(&id(1)));
        }
        assert_eq!(at(&n, &a), "Other files/");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_log_and_the_uploads_meet() {
        let d = folder("log");
        let (n, log) = (Notes::new(&d), d.join("log"));
        let name: fn(&Who) -> Option<String> = |w| match w {
            Who::Serial(s) => Some(format!("Phone {s}")),
            Who::Session(_) => None,
        };
        let p = |who| Pending {
            who: Arc::new(who),
            began: Instant::now(),
        };
        let (a, b) = ("a".repeat(32), "b".repeat(32));
        {
            let mut u = lock(&UPLOADS);
            u.pending.insert(a.clone(), p(Who::Serial("7".into())));
            u.pending.insert(
                b.clone(),
                p(Who::Session("secret-token".to_string().into())),
            );
        }
        fs::write(
            &log,
            format!("{a} 100 1798148400.123 201\nzz 5 5 201\n{b} 10"),
        )
        .unwrap();
        ended(&log, name, &n);
        assert_eq!(n.uploads(), [(1_798_148_400, 100, "Phone 7".to_string())]);
        fs::write(
            &log,
            format!("{a} 100 1798148400.123 201\nzz 5 5 201\n{b} 100 1798148401.000 200\n"),
        )
        .unwrap();
        ended(&log, name, &n);
        assert_eq!(n.uploads().len(), 1, "a phone nobody can name");
        assert!(lock(&UPLOADS).pending.is_empty());
        // One that broke off is forgotten, never noted.
        let mut u = lock(&UPLOADS);
        u.pending.insert(a.clone(), p(Who::Serial("7".into())));
        drop(u);
        fs::write(&log, format!("{a} 100 1798148402.0 499\n")).unwrap();
        ended(&log, name, &n);
        assert_eq!(n.uploads().len(), 1);
        assert!(lock(&UPLOADS).pending.is_empty());
        assert!(!fs::read_to_string(&n.sent).unwrap().contains("secret"));
        // A device that is not signed in, again and again: nobody waits for
        // these, and the file still does not grow without end.
        let line = format!("{b} 100 1798148402.0 401\n");
        fs::write(&log, line.repeat(LOG_MOST as usize / line.len() + 2)).unwrap();
        // While another one is at it, this one goes on at once.
        let busy = lock(&ONE);
        ended_if_free(&log, name, &n);
        assert!(fs::metadata(&log).unwrap().len() > LOG_MOST);
        drop(busy);
        ended_if_free(&log, name, &n);
        assert_eq!(fs::metadata(&log).unwrap().len(), 0);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn names_of_ones_own() {
        assert_eq!(own_name(" Trip/2026 ").as_deref(), Some("Trip 2026"));
        assert_eq!(own_name(" .. "), None);
        assert_eq!(own_name(&"x".repeat(100)).unwrap().len(), NAME_MOST);
    }
}
