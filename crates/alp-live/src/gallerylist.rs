// SPDX-License-Identifier: AGPL-3.0-or-later
//! The gallery's photos and videos as a list of our own, in the index: the
//! Files page (`filelist`) shows, sorts and searches it. The photo service
//! keeps phone uploads under names nobody can read; here each has its real
//! name, day, size and the phone or camera that made it.
//!
//! Made for libraries of millions: read in pages of 1000 that never start
//! from the front again, written straight to the disk, nothing held in
//! memory but the changes since the last full reading.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufRead, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

use crate::immich::unix_of_iso;
use crate::import::{unword, word};
use crate::layout::{self, Day};
use crate::whose::{Notes, number, text};

const PAGE: usize = 1000;
/// With more changes than this, the whole list is read again.
const MOST_CHANGES: usize = 20_000;
/// Where the photo service sees the imported folders.
const IMPORTS: &str = "/archive/";

/// One photo or video of the gallery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub id: String,
    pub name: String,
    /// 0: not known yet.
    pub size: u64,
    pub day: Option<Day>,
    /// The phone or camera, as its make and model; empty: not known.
    pub device: String,
    /// An imported file: its place in the archive's folders.
    pub at: Option<PathBuf>,
    /// Any other: its place in the photo service's own store, as
    /// `upload/…` or `library/…`.
    pub store: Option<PathBuf>,
    /// The id of a live photo's moving half.
    pub live: Option<String>,
    pub favourite: bool,
    /// In the Archive: the gallery's timeline does not show it.
    pub archived: bool,
    /// [`crate::filelist::shape`]
    pub shape: u8,
}

/// What the gallery knows of an imported file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    pub id: u128,
    pub favourite: bool,
    pub archived: bool,
    pub shape: u8,
}

/// Every imported file the gallery shows, by its place: two numbers each, so
/// a million need little memory.
#[derive(Default)]
pub struct Imported(Vec<(u64, Known)>);

fn short(at: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    at.hash(&mut h);
    h.finish()
}

impl Imported {
    pub fn of(&self, at: &Path) -> Option<&Known> {
        let n = short(at);
        let i = self.0.binary_search_by_key(&n, |(k, _)| *k).ok()?;
        Some(&self.0[i].1)
    }
}

/// An id of the photo service.
fn id_of(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| s.len() == 36 && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .map(str::to_string)
}

/// A path the photo service gave, below `top`; never out of it.
fn below(v: &Value, top: &str) -> Option<PathBuf> {
    let p = PathBuf::from(v.as_str()?.strip_prefix(top)?);
    p.components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
        .then_some(p)
}

/// Its place in the archive's folders from the service's own path.
pub(crate) fn imported(v: &Value) -> Option<PathBuf> {
    below(v, IMPORTS)
}

/// Its place in the store from the service's own path (`/data/upload/…`).
pub fn in_store(v: &Value) -> Option<PathBuf> {
    below(v, "/data/").filter(|p| p.starts_with("upload") || p.starts_with("library"))
}

impl Asset {
    /// From the photo service's answer. `None` for what is not shown (in
    /// its trash, or the moving half of a live photo).
    fn read(v: &Value) -> Option<(String, Option<Self>)> {
        let id = id_of(&v["id"])?;
        let shown = v["isTrashed"] != true
            && matches!(v["visibility"].as_str(), Some("timeline" | "archive"));
        if !shown {
            return Some((id, None));
        }
        let e = &v["exifInfo"];
        Some((
            id.clone(),
            Some(Self {
                id,
                name: v["originalFileName"].as_str().unwrap_or("?").to_string(),
                size: e["fileSizeInByte"].as_u64().unwrap_or(0),
                day: v["localDateTime"].as_str().and_then(Day::parse),
                device: layout::camera_name(e["make"].as_str(), e["model"].as_str())
                    .unwrap_or_default(),
                at: below(&v["originalPath"], IMPORTS),
                store: in_store(&v["originalPath"]),
                live: id_of(&v["livePhotoVideoId"]),
                favourite: v["isFavorite"] == true,
                archived: v["visibility"] == "archive",
                shape: {
                    let (w, h) = crate::immich::measures(e);
                    crate::filelist::shape(w.unwrap_or(0), h.unwrap_or(0))
                },
            }),
        ))
    }

    fn line(&self) -> String {
        let one = |t: &str| match t {
            "" => "-".to_string(),
            "-" => "%2d".to_string(),
            "." | ".." => "?".to_string(),
            t => word(Path::new(t)),
        };
        format!(
            "{} {} {} {} {} {} {} {} {}{} {}",
            self.id,
            self.size,
            self.day.map_or("-".into(), Day::day_folder),
            one(&self.name.replace('/', " ")),
            one(&self.device),
            self.at.as_deref().map_or("-".into(), word),
            self.store.as_deref().map_or("-".into(), word),
            self.live.as_deref().unwrap_or("-"),
            if self.favourite { "f" } else { "-" },
            if self.archived { "a" } else { "-" },
            self.shape,
        )
    }

    fn parse(l: &str) -> Option<Self> {
        let w: Vec<&str> = l.split(' ').collect();
        let [id, size, day, name, device, at, store, live, flags, shape] = w[..] else {
            return None;
        };
        let one = |t: &str| match t {
            "-" => Some(String::new()),
            t => unword(t).map(|p| p.to_string_lossy().into_owned()),
        };
        let path = |t: &str| match t {
            "-" => Some(None),
            t => unword(t).map(Some),
        };
        Some(Self {
            id: id.into(),
            size: size.parse().ok()?,
            day: Day::parse(day),
            name: one(name)?,
            device: one(device)?,
            at: path(at)?,
            store: path(store)?,
            live: (live != "-").then(|| live.to_string()),
            favourite: flags.starts_with('f'),
            archived: flags.ends_with('a'),
            shape: shape.parse().ok()?,
        })
    }
}

/// One writer at a time: a reading, or deleted photos leaving the list.
static WRITES: Mutex<()> = Mutex::new(());

fn writes() -> std::sync::MutexGuard<'static, ()> {
    WRITES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The list's files.
pub struct List {
    /// Everything at the last full reading.
    all: PathBuf,
    /// Changed since; a later line wins; `gone <id>` for one that left.
    changes: PathBuf,
    /// Since when the next reading asks (the photo service's time words).
    since: PathBuf,
}

/// Sees every photo that is read, and when the photo service made its entry
/// (`whose`).
pub type See<'a> = &'a mut dyn FnMut(&Asset, Option<u64>);

fn created(v: &Value) -> Option<u64> {
    v["createdAt"].as_str().and_then(unix_of_iso)
}

/// Asks the photo service (`POST /search/metadata`).
pub type Ask<'a> = &'a mut dyn FnMut(Value) -> Result<Value, String>;

impl List {
    pub fn new(folder: &Path) -> Self {
        Self {
            all: folder.join("gallery.list"),
            changes: folder.join("gallery.changes"),
            since: folder.join("gallery.since"),
        }
    }

    /// Was the whole gallery read once?
    pub fn complete(&self) -> bool {
        self.all.exists()
    }

    fn unfinished(&self) -> PathBuf {
        self.all.with_extension("list.new")
    }

    /// The last word about every photo that changed, and how many words
    /// there are in the file.
    fn changed(&self) -> io::Result<(Changed, usize)> {
        let mut by = HashMap::new();
        let mut words = 0;
        match fs::File::open(&self.changes) {
            Ok(f) => lines(f, &mut |pos, l| {
                if let Some(id) = l.strip_prefix("gone ") {
                    by.insert(id.to_string(), None);
                } else if let Some(a) = Asset::parse(l) {
                    by.insert(a.id.clone(), Some((pos, a)));
                } else {
                    return;
                }
                words += 1;
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok((by, words))
    }

    /// The whole list, or what the first reading has so far. That one gets
    /// its name at the end, maybe between the two looks: so a third.
    fn open(&self) -> io::Result<Option<fs::File>> {
        for at in [&self.all, &self.unfinished(), &self.all] {
            match fs::File::open(at) {
                Ok(f) => return Ok(Some(f)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    }

    /// Every photo and video, one after the other. While the first reading
    /// is under way: those it has so far. An error: not all were said.
    pub fn each(&self, say: &mut dyn FnMut(Asset)) -> io::Result<()> {
        self.each_at(&mut |_, _, a| say(a))
    }

    /// [`Self::each`] with where its line begins, and whether that is among
    /// the changes ([`Self::at`]).
    pub fn each_at(&self, say: &mut dyn FnMut(u64, bool, Asset)) -> io::Result<()> {
        let all = self.open()?;
        let (mut changed, _) = self.changed()?;
        if let Some(all) = all {
            lines(all, &mut |pos, l| {
                let id = l.split(' ').next().unwrap_or_default();
                match changed.remove(id) {
                    Some(Some((pos, a))) => say(pos, true, a),
                    Some(None) => {}
                    None => {
                        if let Some(a) = Asset::parse(l) {
                            say(pos, false, a);
                        }
                    }
                }
            })?;
        }
        for (pos, a) in changed.into_values().flatten() {
            say(pos, true, a);
        }
        Ok(())
    }

    /// The photos whose lines begin there.
    pub fn at(&self, places: &[u64], changed: bool) -> io::Result<Vec<Option<Asset>>> {
        let f = match changed {
            true => Some(fs::File::open(&self.changes)?),
            false => self.open()?,
        };
        Ok(match f {
            Some(f) => lines_at(f, places)?
                .iter()
                .map(|l| Asset::parse(l))
                .collect(),
            None => vec![None; places.len()],
        })
    }

    /// The files of the list now ([`Stamp`]).
    pub fn stamps(&self) -> [Stamp; 2] {
        let all = [&self.all, &self.unfinished()]
            .into_iter()
            .map(|p| Stamp::of(p))
            .find(|s| *s != Stamp::default());
        [all.unwrap_or_default(), Stamp::of(&self.changes)]
    }

    /// Every imported file the gallery shows. Kept until the list changes.
    pub fn imported(&self) -> io::Result<Arc<Imported>> {
        type Kept = Option<(PathBuf, [Stamp; 2], Arc<Imported>)>;
        static KEPT: Mutex<Kept> = Mutex::new(None);
        let now = self.stamps();
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, then, known)) = kept.as_ref()
            && (at, then) == (&self.all, &now)
        {
            return Ok(known.clone());
        }
        let mut all = Vec::new();
        self.each(&mut |a| {
            if let (Some(at), Some(id)) = (&a.at, number(&a.id)) {
                let (favourite, archived, shape) = (a.favourite, a.archived, a.shape);
                all.push((
                    short(at),
                    Known {
                        id,
                        favourite,
                        archived,
                        shape,
                    },
                ));
            }
        })?;
        all.sort_unstable_by_key(|(k, _)| *k);
        let all = Arc::new(Imported(all));
        *kept = Some((self.all.clone(), now, all.clone()));
        Ok(all)
    }

    /// What was just changed in the photo service stands on the list at once;
    /// its next reading says the same. While the list is being read that says
    /// it alone.
    pub fn note(&self, ids: &HashSet<u128>, change: &dyn Fn(&mut Asset) -> bool) -> io::Result<()> {
        let Ok(_one) = WRITES.try_lock() else {
            return Ok(());
        };
        let mut add = String::new();
        self.each(&mut |mut a| {
            if number(&a.id).is_some_and(|n| ids.contains(&n)) {
                add += &match change(&mut a) {
                    true => a.line(),
                    false => format!("gone {}", a.id),
                };
                add.push('\n');
            }
        })?;
        self.add(&add)
    }

    fn add(&self, lines: &str) -> io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.changes)?;
        // A line cut off by a power cut ends here.
        f.write_all(b"\n")?;
        f.write_all(lines.as_bytes())?;
        f.sync_all()
    }

    pub fn count(&self) -> io::Result<u64> {
        let mut n = 0;
        self.each(&mut |_| n += 1)?;
        Ok(n)
    }

    /// The photo service's id of an imported file.
    pub fn id_of(&self, at: &Path) -> io::Result<Option<String>> {
        Ok(self.imported()?.of(at).map(|k| text(k.id)))
    }

    /// The photo service's ids of these imported files.
    pub fn ids_in(&self, at: &HashSet<PathBuf>) -> io::Result<Vec<String>> {
        let mut ids = Vec::new();
        if !at.is_empty() {
            self.each(&mut |a| {
                if a.at.as_ref().is_some_and(|p| at.contains(p)) {
                    ids.push(a.id);
                }
            })?;
        }
        Ok(ids)
    }

    /// Take photos that were deleted for good out of the list, with all it
    /// says about them.
    pub fn without(&self, gone: &HashSet<String>) -> std::io::Result<()> {
        let _one = writes();
        for at in [&self.all, &self.changes] {
            crate::import::without(at, &|l| {
                let id = l.strip_prefix("gone ").unwrap_or(l);
                gone.contains(id.split(' ').next().unwrap_or_default())
            })?;
        }
        if let Some(folder) = self.all.parent() {
            Notes::new(folder).without(gone)?;
        }
        Ok(())
    }

    /// Read the whole gallery. `now`: the time before it began. `go_on`:
    /// asked between pages.
    pub fn read_all(
        &self,
        now: &str,
        ask: Ask,
        see: See,
        go_on: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), String> {
        let _one = writes();
        let io = |e: std::io::Error| e.to_string();
        if let Some(d) = self.all.parent() {
            fs::create_dir_all(d).map_err(io)?;
        }
        let new = self.unfinished();
        let mut out = BufWriter::new(fs::File::create(&new).map_err(io)?);
        let mut n = 0u64;
        // Each page starts at the last one's time; those of that very time
        // come again and are left out. Only when one time fills a page does
        // the service count its way through (`cursor`).
        let mut from: Option<String> = None;
        let mut cursor = Value::Null;
        let mut seen: HashSet<String> = HashSet::new();
        loop {
            if !go_on(n) {
                return Err("stopped".into());
            }
            let mut filter = json!({"visibility": {"in": ["timeline", "archive"]},
                                    "trashedAt": {"eq": null}});
            if let Some(t) = &from {
                filter["takenAt"] = json!({"gte": t});
            }
            let mut body = json!({"filter": filter, "size": PAGE, "withExif": true,
                "orderBy": {"field": "fileCreatedAt", "direction": "asc"}});
            if !cursor.is_null() {
                body["cursor"] = cursor.take();
            }
            let r = ask(body)?;
            let items = r["assets"]["items"]
                .as_array()
                .ok_or("the photo service gave no list")?;
            for v in items {
                if let Some((id, Some(a))) = Asset::read(v)
                    && !seen.contains(&id)
                {
                    see(&a, created(v));
                    writeln!(out, "{}", a.line()).map_err(io)?;
                    n += 1;
                }
            }
            // Shown while it grows.
            out.flush().map_err(io)?;
            let next = &r["assets"]["nextCursor"];
            if next.is_null() {
                break;
            }
            let time = |v: &Value| v["fileCreatedAt"].as_str().map(str::to_string);
            let last = items.last().and_then(time);
            if last.is_some() && last != from {
                seen = items
                    .iter()
                    .filter(|v| time(v) == last)
                    .filter_map(|v| v["id"].as_str().map(str::to_string))
                    .collect();
                from = last;
            } else {
                seen.extend(
                    items
                        .iter()
                        .filter_map(|v| v["id"].as_str().map(str::to_string)),
                );
                cursor = next.clone();
            }
        }
        out.get_ref().sync_all().map_err(io)?;
        // The new list first; until it stands, the old one goes on with its
        // changes and its time. The changes read before it say nothing it
        // does not know, and an older time only asks for more again: so a
        // stop at any point here leaves out nothing (K030-01).
        fs::rename(&new, &self.all).map_err(io)?;
        if let Some(d) = self.all.parent() {
            fs::File::open(d).and_then(|d| d.sync_all()).map_err(io)?;
        }
        match fs::remove_file(&self.changes) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(e)),
            _ => {}
        }
        self.set_since(now)
    }

    /// Read what changed since the last time. `false`: too much, or never
    /// read: the whole gallery has to be read.
    pub fn read_changes(&self, now: &str, ask: Ask, see: See) -> Result<bool, String> {
        let _one = writes();
        let since = fs::read_to_string(&self.since).unwrap_or_default();
        let since = since.lines().next();
        let (Some(since), true) = (since, self.complete()) else {
            return Ok(false);
        };
        // Every word counts, also a second one about the same photo: the
        // file is read at every look at the list.
        let (before, mut n) = self.changed().map_err(|e| e.to_string())?;
        let mut add = String::new();
        let mut cursor = Value::Null;
        // A service that says the same page again and again ends it.
        let mut asked: HashSet<String> = HashSet::new();
        loop {
            let mut body = json!({"filter": {"updatedAt": {"gte": since}},
                "size": PAGE, "withExif": true,
                "orderBy": {"field": "fileCreatedAt", "direction": "asc"}});
            if !cursor.is_null() {
                body["cursor"] = cursor.take();
            }
            let r = ask(body)?;
            let items = r["assets"]["items"]
                .as_array()
                .ok_or("the photo service gave no list")?;
            for (v, (id, a)) in items.iter().filter_map(|v| Some((v, Asset::read(v)?))) {
                if let Some(a) = &a {
                    see(a, created(v));
                }
                if before.get(&id).map(|b| b.as_ref().map(|(_, b)| b)) == Some(a.as_ref()) {
                    continue;
                }
                add += &a.map_or_else(|| format!("gone {id}"), |a| a.line());
                add.push('\n');
                n += 1;
            }
            if n > MOST_CHANGES {
                return Ok(false);
            }
            cursor = r["assets"]["nextCursor"].clone();
            if cursor.is_null() {
                break;
            }
            if !asked.insert(cursor.to_string()) {
                return Err("the photo service gave the same page again".into());
            }
        }
        self.add(&add).map_err(|e| e.to_string())?;
        self.set_since(now)?;
        Ok(true)
    }

    fn set_since(&self, now: &str) -> Result<(), String> {
        let new = self.since.with_extension("new");
        fs::write(&new, now)
            .and_then(|()| fs::rename(&new, &self.since))
            .map_err(|e| e.to_string())
    }
}

type Changed = HashMap<String, Option<(u64, Asset)>>;

/// Every line of `f` and where it begins. One with bytes that are no text (a
/// disk error) is handed on as such and says nothing; the ones after it still
/// count.
pub(crate) fn lines(f: fs::File, say: &mut dyn FnMut(u64, &str)) -> io::Result<()> {
    let mut f = BufReader::new(f);
    let mut l = Vec::new();
    let mut at = 0;
    loop {
        l.clear();
        let n = f.read_until(b'\n', &mut l)?;
        if n == 0 {
            return Ok(());
        }
        let text = l.strip_suffix(b"\n").unwrap_or(&l);
        say(at, &String::from_utf8_lossy(text));
        at += n as u64;
    }
}

/// The lines that begin at these places.
pub(crate) fn lines_at(f: fs::File, places: &[u64]) -> io::Result<Vec<String>> {
    let mut f = BufReader::new(f);
    let mut all = Vec::with_capacity(places.len());
    for at in places {
        f.seek(SeekFrom::Start(*at))?;
        let mut l = Vec::new();
        f.read_until(b'\n', &mut l)?;
        let text = l.strip_suffix(b"\n").unwrap_or(&l);
        all.push(String::from_utf8_lossy(text).into_owned());
    }
    Ok(all)
}

/// A list's file as it was: another one has the place by now, or this one
/// grew.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stamp {
    file: (u64, u64),
    len: u64,
    changed: (i64, i64),
}

impl Stamp {
    /// Nothing there is a stamp too.
    pub fn of(at: &Path) -> Self {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(at).map_or_else(
            |_| Self::default(),
            |m| Self {
                file: (m.dev(), m.ino()),
                len: m.len(),
                changed: (m.mtime(), m.mtime_nsec()),
            },
        )
    }

    /// For a list that is in no file: a number made of what is on it.
    pub fn number(n: u64) -> Self {
        Self {
            file: (u64::MAX, n),
            len: 1,
            changed: (0, 0),
        }
    }

    /// Is every line of `self` still where it was in `now`? Lines are only
    /// added to a list; anything else is a new file.
    pub fn still(&self, now: &Self) -> bool {
        self.len == 0 || (self.file == now.file && self.len <= now.len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(n: usize, time: usize) -> Value {
        json!({"id": format!("00000000-0000-4000-8000-{n:012}"), "originalFileName": format!("IMG {n}.jpg"),
            "fileCreatedAt": format!("2026-12-10T00:00:{:02}.{:03}Z", time / 1000, time % 1000),
            "localDateTime": "2026-12-10T02:00:00.000Z",
            "originalPath": if n == 3 { "/archive/Cameras/Canon EOS/2026/2026-12/IMG 3.jpg" } else { "/data/upload/a/x.jpg" },
            "isTrashed": false, "visibility": "timeline",
            "exifInfo": {"make": "Google", "model": "Pixel 9", "fileSizeInByte": 5}})
    }

    /// A photo service of its own small kind.
    struct Service(Vec<Value>);
    impl Service {
        fn ask(&self, q: &Value) -> Value {
            let after = q["filter"]["takenAt"]["gte"].as_str().unwrap_or("");
            let skip: usize = q["cursor"].as_str().map_or(0, |c| c.parse().unwrap());
            let mut v: Vec<&Value> = self
                .0
                .iter()
                .filter(|a| a["fileCreatedAt"].as_str().unwrap() >= after)
                .filter(|a| a["isTrashed"] != true || q["filter"].get("trashedAt").is_none())
                .collect();
            v.sort_by_key(|a| a["fileCreatedAt"].as_str().unwrap().to_string());
            let page: Vec<_> = v.iter().skip(skip).take(PAGE).collect();
            let more = v.len() > skip + PAGE;
            json!({"assets": {"items": page,
                "nextCursor": if more { json!((skip + PAGE).to_string()) } else { Value::Null }}})
        }
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("alp-gallist-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn every_photo_once_whatever_the_pages() {
        // Many at one time (a burst, or files without a date): 1500 of them.
        for same in [0usize, 1500] {
            let s = Service(
                (0..2600)
                    .map(|n| asset(n, if n < same { 7 } else { n }))
                    .collect(),
            );
            let d = folder(&format!("pages{same}"));
            let l = List::new(&d);
            assert!(!l.complete());
            l.read_all(
                "2026-12-11T00:00:00Z",
                &mut |q| Ok(s.ask(&q)),
                &mut |_, _| {},
                &mut |_| true,
            )
            .unwrap();
            let mut ids = Vec::new();
            l.each(&mut |a| ids.push(a.id)).unwrap();
            ids.sort();
            let n = ids.len();
            ids.dedup();
            assert_eq!((n, ids.len()), (2600, 2600));
            assert_eq!(
                l.id_of(Path::new("Cameras/Canon EOS/2026/2026-12/IMG 3.jpg"))
                    .unwrap()
                    .as_deref(),
                s.0[3]["id"].as_str()
            );
            let _ = fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn changes_replace_add_and_take_away() {
        let mut s = Service((0..5).map(|n| asset(n, n)).collect());
        let d = folder("changes");
        let l = List::new(&d);
        assert_eq!(
            l.read_changes("t", &mut |q| Ok(s.ask(&q)), &mut |_, _| {}),
            Ok(false)
        );
        l.read_all("t", &mut |q| Ok(s.ask(&q)), &mut |_, _| {}, &mut |_| true)
            .unwrap();
        s.0[0]["isTrashed"] = json!(true);
        s.0[1]["originalFileName"] = json!("beach.jpg");
        s.0[2]["visibility"] = json!("hidden");
        s.0.push(asset(9, 9));
        for _ in 0..2 {
            assert_eq!(
                l.read_changes("t2", &mut |q| Ok(s.ask(&q)), &mut |_, _| {}),
                Ok(true)
            );
            let mut names = Vec::new();
            l.each(&mut |a| names.push(a.name)).unwrap();
            names.sort();
            assert_eq!(names, ["IMG 3.jpg", "IMG 4.jpg", "IMG 9.jpg", "beach.jpg"]);
        }
        assert_eq!(l.count().unwrap(), 4);
        // The service does not answer: the list stays as it is.
        assert!(
            l.read_changes("t3", &mut |_| Err("starting".into()), &mut |_, _| {})
                .is_err()
        );
        assert_eq!(l.count().unwrap(), 4);
        // Stopped in the middle: the old list stays too.
        assert!(
            l.read_all("t4", &mut |q| Ok(s.ask(&q)), &mut |_, _| {}, &mut |_| false)
                .is_err()
        );
        assert_eq!(l.count().unwrap(), 4);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_line_holds_any_name() {
        let a = Asset::read(&asset(1, 1)).unwrap().1.unwrap();
        let odd = Asset {
            name: "-".into(),
            device: String::new(),
            size: 0,
            day: None,
            at: Some("Cameras/a b/Β.jpg".into()),
            store: None,
            live: Some("00000000-0000-4000-8000-000000000002".into()),
            ..a.clone()
        };
        assert_eq!(a.device, "Google Pixel 9");
        for x in [a, odd] {
            assert_eq!(Asset::parse(&x.line()), Some(x));
        }
        assert_eq!(Asset::read(&json!({"id": "../x"})), None);
        assert_eq!(
            in_store(&json!("/data/upload/a/x.jpg")),
            Some("upload/a/x.jpg".into())
        );
        for bad in [
            "/data/upload/../../etc/shadow",
            "/data/thumbs/x.jpg",
            "/etc/shadow",
            "/data//etc/shadow",
        ] {
            assert_eq!(in_store(&json!(bad)), None, "{bad}");
        }
    }
}
