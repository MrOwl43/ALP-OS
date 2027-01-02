// SPDX-License-Identifier: AGPL-3.0-or-later
//! The finder's side in alpd (demo 0.70): one way to ask for the files of the
//! archive, of its recycle bin, of the Secret folder and of a disk to import
//! from, and what can be done with what was chosen.
//!
//! The screen never names a file by a path of its own here: it gives back
//! numbers of files that are on the list, or a filter. What they stand for is
//! looked up again on the list (`alp_live::pick`).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::filefound::{
    self, ARCHIVE, BIN, Basket, Chosen, DISK, FOLDERS, Found, LISTS, Line, Rows, Total,
};
use alp_live::filelist::{
    self, Archive, Ask, DeviceKind, File, Filter, Key, Kind, Place, Sort, View,
};
use alp_live::gallerylist::Stamp;
use alp_live::importlist::DiskList;
use alp_live::layout::Day;
use alp_live::marks::{self, Mark, Spot};
use alp_live::pick::{self, Picked};
use alp_live::secret::Hold;
use alp_live::whose;
use alp_live::{bin_files, immich, importjob, secret_move};
use serde_json::{Value, json};

use crate::console::Response;
use crate::live_files::{self, book, gallery, notes};
use crate::live_media::path_names;

/// Ids in one range (a click with Shift).
const RANGE: usize = pick::MOST;

fn wrong(k: &str) -> Fail {
    Fail::new("request.json", format!("\"{k}\" is not known."))
}

pub fn text<'a>(b: &'a Value, k: &str) -> Result<Option<&'a str>, Fail> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_str()
            .filter(|s| s.len() <= 1000)
            .map(Some)
            .ok_or_else(|| Fail::new("request.json", format!("\"{k}\" must be a short text."))),
    }
}

fn number(b: &Value, k: &str) -> Option<usize> {
    b[k].as_u64().and_then(|n| usize::try_from(n).ok())
}

/// What the finder (or an export) asks for.
pub fn ask(b: &Value) -> Result<Ask, Fail> {
    let word = |k: &str| text(b, k);
    let day = |w: &str| match w {
        "none" => Some(None),
        w => Day::parse(w).map(Some),
    };
    let month = |w: &str| {
        let d = Day::parse(&format!("{w}-01"))?;
        Some((d.year(), d.month()))
    };
    let search = word("search")?.unwrap_or_default().trim().to_string();
    Ok(Ask {
        place: word("place")?
            .map(|w| Place::from_word(w).ok_or_else(|| wrong("place")))
            .transpose()?
            .unwrap_or_default(),
        path: match b.get("path") {
            None | Some(Value::Null) => Vec::new(),
            Some(p) => path_names(p)?,
        },
        everywhere: b["everywhere"] == true,
        smart: None,
        best: None,
        wide: match word("way")? {
            None => None,
            Some("wide") => Some(true),
            Some("tall") => Some(false),
            Some(_) => return Err(wrong("way")),
        },
        kind: word("kind")?
            .map(|w| Kind::from_word(w).ok_or_else(|| wrong("kind")))
            .transpose()?,
        device: word("device")?.map(str::to_string),
        year: word("year")?
            .map(|w| w.parse().map_err(|_| wrong("year")))
            .transpose()?,
        format: word("format")?.map(str::to_ascii_lowercase),
        tag: word("tag")?.map(str::to_string),
        pictures: b["pictures"] == true,
        day: word("day")?
            .map(|w| day(w).ok_or_else(|| wrong("day")))
            .transpose()?,
        month: word("month")?
            .map(|w| month(w).ok_or_else(|| wrong("month")))
            .transpose()?,
        sort: word("sort")?
            .map(|w| Sort::from_word(w).ok_or_else(|| wrong("sort")))
            .transpose()?
            .unwrap_or_default(),
        back: b["back"] == true,
        view: match word("view")? {
            None | Some("folders") => View::Folders,
            Some("gallery") => View::Gallery,
            Some(_) => return Err(wrong("view")),
        },
        search,
    })
}

/// The same, with what smart search finds for its words when the person wants
/// that: only in the archive, the photo service knows nothing else. When it
/// does not answer, a list shows what the names find.
fn archive_ask(b: &Value) -> Result<Ask, Fail> {
    let mut a = ask(b)?;
    if by_meaning(b, &a) && smart_on() {
        a.smart = smart(&a.search).ok();
    }
    with_best(a)
}

/// A group of files that were chosen: what was found when the person ticked
/// it, or an error. Never only what the names find, which are other files.
fn archive_group(b: &Value) -> Result<Filter, Fail> {
    group(b, &smart)
}

fn group(b: &Value, smart: &dyn Fn(&str) -> Result<Ids, Fail>) -> Result<Filter, Fail> {
    let mut a = ask(b)?;
    if by_meaning(b, &a) {
        a.smart = Some(smart(&a.search)?);
    }
    with_best(a).map(Filter::new)
}

/// Photos of the photo service.
type Ids = Arc<HashSet<u128>>;

fn by_meaning(b: &Value, a: &Ask) -> bool {
    b["smart"] == true && !a.search.is_empty()
}

fn with_best(mut a: Ask) -> Result<Ask, Fail> {
    if a.place == Place::Best {
        a.best = Some(best()?);
    }
    Ok(a)
}

/// Is there a smart search on this computer, and is it on (ADR 0056)?
fn smart_on() -> bool {
    Path::new(immich::SMART_SEARCH_ON).exists()
}

/// What smart search finds. Asked once for the same words in a minute: each
/// column and each tick asks again.
fn smart(words: &str) -> Result<Ids, Fail> {
    type Last = Option<(String, Instant, Ids)>;
    static LAST: Mutex<Last> = Mutex::new(None);
    const SAME: Duration = Duration::from_secs(60);
    let lock = || LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((w, at, ids)) = lock().as_ref()
        && w == words
        && at.elapsed() < SAME
    {
        return Ok(ids.clone());
    }
    if !smart_on() {
        return Err(no_smart());
    }
    match immich::smart_search(words) {
        Ok(ids) => {
            let ids: HashSet<u128> = ids.iter().filter_map(|i| whose::number(i)).collect();
            let ids = Arc::new(ids);
            *lock() = Some((words.to_string(), Instant::now(), ids.clone()));
            Ok(ids)
        }
        Err(e) => {
            eprintln!("alpd: files: smart search did not answer: {}", e.message);
            Err(Fail::new(
                "files.smart_away",
                "Smart search does not answer now. Nothing was changed. Try again in a moment.",
            ))
        }
    }
}

fn no_smart() -> Fail {
    Fail::new(
        "files.no_smart",
        "This needs smart search, and smart search is off.",
    )
}

/// What makes a calm picture behind the screen, and what does not.
const GOOD: [&str; 9] = [
    "landscape",
    "beach",
    "mountains",
    "sunset",
    "snow",
    "forest",
    "lake",
    "flowers",
    "animal",
];
const BAD: [&str; 7] = [
    "person",
    "people",
    "portrait",
    "selfie",
    "document",
    "receipt",
    "screenshot",
];

/// The photos that suit a background: what smart search finds for [`GOOD`]
/// and not for [`BAD`]. New photos take part after an hour.
fn best() -> Result<Ids, Fail> {
    static LAST: Mutex<Option<(Instant, Ids)>> = Mutex::new(None);
    const SAME: Duration = Duration::from_secs(3600);
    if !smart_on() {
        return Err(no_smart());
    }
    // Held while it asks: two lists of one page do not ask twice.
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, ids)) = last.as_ref()
        && at.elapsed() < SAME
    {
        return Ok(ids.clone());
    }
    let of = |words: &[&str]| -> Result<HashSet<u128>, Fail> {
        let mut all = HashSet::new();
        for w in words {
            let ids = immich::smart_search(w)?;
            all.extend(ids.iter().filter_map(|i| whose::number(i)));
        }
        Ok(all)
    };
    let (good, bad) = (of(&GOOD)?, of(&BAD)?);
    let ids: Ids = Arc::new(good.difference(&bad).copied().collect());
    *last = Some((Instant::now(), ids.clone()));
    Ok(ids)
}

/// The archive's own files.
struct Own(Archive);

fn own() -> Result<Own, Fail> {
    Ok(Own(live_files::archive().map_err(filelist::unread)?))
}

impl Rows for Own {
    fn each(&self, say: &mut dyn FnMut(u64, File)) -> std::io::Result<()> {
        self.0.each_at(say)
    }
    fn at(&self, places: &[u64]) -> std::io::Result<Vec<Option<File>>> {
        self.0.at(places)
    }
    fn lists(&self) -> Vec<Stamp> {
        let [all, changes] = self.0.gallery.stamps();
        vec![Stamp::of(&self.0.catalog), all, changes]
    }
    fn notes(&self) -> Vec<Stamp> {
        let mut v = notes().stamps();
        v.push(book().stamp());
        v.push(bin_files::stamp(&alp_live::index::path("alp")));
        v
    }
    fn made(&self) -> Vec<Vec<String>> {
        self.0.marks.made().map(<[String]>::to_vec).collect()
    }
}

/// What is in the recycle bin: the photo service's and the archive's own.
struct Bin {
    files: Vec<File>,
    number: u64,
}

/// The bin as it was looked at last: the screen pages through it.
static SEEN: Mutex<Option<(Instant, Arc<Bin>)>> = Mutex::new(None);
const SEEN_FOR: Duration = Duration::from_secs(20);

fn seen() -> std::sync::MutexGuard<'static, Option<(Instant, Arc<Bin>)>> {
    SEEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What is in the bin is another thing now.
pub fn bin_changed() {
    *seen() = None;
}

/// `fresh`: as it is now.
fn bin(fresh: bool) -> Result<Arc<Bin>, Fail> {
    if let Some((at, b)) = seen().as_ref()
        && !fresh
        && at.elapsed() < SEEN_FOR
    {
        return Ok(b.clone());
    }
    let marks = book().load().map_err(filelist::unread)?;
    let now = whose::unix_now();
    let mut files = Vec::new();
    if marks.bin().next().is_some() {
        filelist::cataloged(&live_files::catalog(), &mut |mut f| {
            let Key::Archive(at) = f.key.clone() else {
                return;
            };
            if let Some(b) = marks.binned(&at) {
                marks.on(&at, &mut f);
                f.days_left = Some(b.days_left(now));
                files.push(f);
            }
        })
        .map_err(filelist::unread)?;
    }
    if immich::family_key().is_some() {
        files.extend(immich::binned_files()?.into_iter().map(|mut f| {
            if let Key::Gallery(id) = &f.key
                && let Some(n) = marks.name(id)
            {
                f.name = n;
            }
            f
        }));
    }
    // The photo service gives them in any order.
    files.sort_by_cached_key(File::id);
    let number = (files.iter()).fold(files.len() as u64, |n, f| n.rotate_left(5) ^ f.id());
    let b = Arc::new(Bin { files, number });
    *seen() = Some((Instant::now(), b.clone()));
    Ok(b)
}

/// How many files only alpd's own bin has.
pub fn binned_here() -> Result<u64, Fail> {
    let marks = book().load().map_err(filelist::unread)?;
    Ok(marks.bin().count() as u64)
}

impl Rows for Bin {
    fn each(&self, say: &mut dyn FnMut(u64, File)) -> std::io::Result<()> {
        (self.files.iter().enumerate()).for_each(|(n, f)| say(n as u64, f.clone()));
        Ok(())
    }
    fn at(&self, places: &[u64]) -> std::io::Result<Vec<Option<File>>> {
        let one = |n: &u64| self.files.get(usize::try_from(*n).ok()?).cloned();
        Ok(places.iter().map(one).collect())
    }
    fn lists(&self) -> Vec<Stamp> {
        vec![Stamp::number(self.number)]
    }
}

/// `POST files/list`: what the finder shows of the archive or of its bin.
pub fn list(b: &Value) -> Result<Response, Fail> {
    let a = archive_ask(b)?;
    if a.place == Place::Bin {
        // Asked for anew at every look; its pages come from that one.
        let fresh = b["list"].is_null();
        return answer(BIN, b, a, &*bin(fresh)?, &archive_group, &|_| {});
    }
    live_files::refresh(false);
    answer(ARCHIVE, b, a, &own()?, &archive_group, &|v| {
        v["smart"] = smart_on().into();
        // The first reading of a gallery: the list is still growing.
        v["reading"] = json!(live_files::reading_so_far());
    })
}

fn changed() -> Fail {
    Fail::new(
        "files.changed",
        "The list of files changed. It is shown again.",
    )
}

/// The answer for the list `of`: the first page with everything that is known
/// of the whole, or the files from `from` on of the list `list`. `group`:
/// reads a group of the choice.
pub fn answer(
    of: &'static str,
    b: &Value,
    a: Ask,
    rows: &dyn Rows,
    group: &dyn Fn(&Value) -> Result<Filter, Fail>,
    more: &dyn Fn(&mut Value),
) -> Result<Response, Fail> {
    let picked = match &b["picked"] {
        Value::Null => Picked::default(),
        v => picked(v, group)?,
    };
    let marked = |f: &File| picked.takes(f);
    let shown = |from: usize, found: &Found| -> Result<Vec<Value>, Fail> {
        let page = found.page(from, rows).map_err(filelist::unread)?;
        Ok(page
            .iter()
            .map(|f| match f {
                Some(f) => {
                    let mut v = file(f);
                    v["on"] = marked(f).into();
                    v
                }
                // Deleted since the list was made: its place stays empty.
                None => Value::Null,
            })
            .collect())
    };
    let from = number(b, "from").unwrap_or(0);
    if let Some(n) = b["list"].as_u64() {
        let found = LISTS.again(of, n, rows).ok_or_else(changed)?;
        let first = number(b, "folders_from");
        return Ok(Response::json(
            200,
            &json!({"list": n, "from": from, "files": shown(from, &found)?,
                "folders": first.map(|n| folders(&found, n))}),
        ));
    }
    let (n, found) = LISTS.open(of, &a, rows).map_err(filelist::unread)?;
    let m = &found.menus;
    let mut v = json!({
        "list": n, "from": from, "files": shown(from, &found)?, "shown": found.shown(),
        "folders": folders(&found, 0), "all_folders": found.folders.len(),
        "total": total(&found.total),
        "days": found.days.iter().map(|(d, n)| json!([d.map(Day::day_folder), n])).collect::<Vec<_>>(),
        // One letter for each picture (`filelist::shape`).
        "shapes": found.shapes.iter().map(|s| char::from(b'!' + s)).collect::<String>(),
        "menus": {
            "kinds": Kind::ALL.iter().filter(|k| m.kinds.contains(k)).map(|k| k.word()).collect::<Vec<_>>(),
            "devices": m.devices, "formats": m.formats, "tags": m.tags,
            "years": m.years.iter().rev().collect::<Vec<_>>(),
        },
    });
    more(&mut v);
    Ok(Response::json(200, &v))
}

fn folders(found: &Found, from: usize) -> Vec<Value> {
    (found.folders.iter().skip(from).take(FOLDERS))
        .map(|f| {
            json!({"name": f.name, "files": f.files, "bytes": f.bytes,
                "day": f.day.map(Day::day_folder), "own": f.own})
        })
        .collect()
}

fn total(t: &Total) -> Value {
    let kinds: BTreeMap<&str, u64> = Kind::ALL.iter().map(|k| k.word()).zip(t.kinds).collect();
    json!({"files": t.files, "bytes": t.bytes, "kinds": kinds})
}

/// A file as the screen gets it. Names come from disks and phones anyone
/// could have written to: the screen shows them as plain text.
pub fn file(f: &File) -> Value {
    json!({
        "id": pick::hex(f.id()), "name": f.name, "kind": f.kind.word(), "size_bytes": f.size,
        "day": f.day.map(Day::day_folder), "device": f.device, "folder": f.folder(),
        "tags": f.tags, "favourite": f.favourite, "archived": f.archived,
        "days_left": f.days_left, "copy": f.copy.is_some(), "key": f.key.json(),
        // A photo of the archive's own folders has its small picture there.
        "small": matches!(f.key, Key::Archive(_)).then(|| f.asset_id()).flatten(),
        "usual": whose::folder_of(&f.name),
    })
}

/// What was chosen, step by step: `[["+", "<id>"], ["-", {filter}], …]`.
pub fn picked<G>(v: &Value, group: &dyn Fn(&Value) -> Result<G, Fail>) -> Result<Picked<G>, Fail> {
    let wrong = || Fail::new("request.json", "\"picked\" is not a choice of files.");
    let mut p = Picked::default();
    for step in v.as_array().ok_or_else(wrong)? {
        let on = match step[0].as_str() {
            Some("+") => true,
            Some("-") => false,
            _ => return Err(wrong()),
        };
        let few = match &step[1] {
            Value::String(id) => p.file(pick::from_hex(id).ok_or_else(wrong)?, on),
            g if g.is_object() => p.group(group(g)?, on),
            _ => return Err(wrong()),
        };
        if !few {
            return Err(Fail::new(
                "files.too_many",
                "These are too many single files. Choose whole folders instead.",
            ));
        }
    }
    Ok(p)
}

/// A choice of the archive's files.
pub fn archive_picked(v: &Value) -> Result<Picked<Filter>, Fail> {
    picked(v, &archive_group)
}

/// `POST files/chosen {picked, list?, lines?}`: how much is chosen, for each
/// folder and day of the list `list`, and as a list a person can read. In the
/// bin with `now`: as it is now, for the question before a delete.
pub fn chosen(b: &Value) -> Result<Response, Fail> {
    let p = archive_picked(&b["picked"])?;
    if b["place"] == "bin" {
        return counted(BIN, b, &p, &*bin(b["now"] == true)?);
    }
    counted(ARCHIVE, b, &p, &own()?)
}

pub fn counted(
    of: &'static str,
    b: &Value,
    p: &Picked<Filter>,
    rows: &dyn Rows,
) -> Result<Response, Fail> {
    let found = match b["list"].as_u64() {
        Some(n) => Some(LISTS.again(of, n, rows).ok_or_else(changed)?),
        None => None,
    };
    let mut basket = Basket::default();
    let lines = b["lines"] == true;
    let (mut favourites, mut archived, mut copies) = (0u64, 0u64, 0u64);
    let mut these = These::default();
    let c: Chosen = filefound::chosen(found.as_deref(), rows, &|f| p.takes(f), &mut |f, on| {
        if on {
            these.add(f);
        }
        favourites += u64::from(on && f.favourite);
        archived += u64::from(on && f.archived);
        copies += u64::from(on && f.copy.is_some());
        if lines {
            basket.take(f, on);
        }
    })
    .map_err(filelist::unread)?;
    let mut v = total(&c.total);
    v["folders"] = json!(c.folders);
    v["days"] = json!(c.days);
    // What the menu offers: to add them, or to take them out again.
    v["favourites"] = favourites.into();
    v["archived"] = archived.into();
    // Chosen only where they were pasted.
    v["copies"] = copies.into();
    v["these"] = these.word().into();
    if lines {
        let (lines, more) = basket.lines(of == DISK);
        v["lines"] = lines.iter().map(line).collect();
        v["more_lines"] = more.into();
    }
    Ok(Response::json(200, &v))
}

/// Which files were chosen, as one word: what is deleted for good is exactly
/// what the person was asked about.
#[derive(Default)]
struct These {
    files: u64,
    sum: u64,
}

impl These {
    /// In any order.
    fn add(&mut self, f: &File) {
        self.files += 1;
        self.sum = self.sum.wrapping_add(f.id());
    }

    fn word(&self) -> String {
        format!("{}-{}", self.files, pick::hex(self.sum))
    }
}

fn line(l: &Line) -> Value {
    json!({"folder": l.folder, "files": l.files, "bytes": l.bytes, "file": l.file.as_ref().map(file)})
}

/// `POST files/ids {list, from, to}`: the numbers of the files between two
/// clicks.
pub fn ids(b: &Value) -> Result<Response, Fail> {
    if b["place"] == "bin" {
        return range(BIN, b, &*bin(false)?);
    }
    range(ARCHIVE, b, &own()?)
}

pub fn range(of: &'static str, b: &Value, rows: &dyn Rows) -> Result<Response, Fail> {
    let (Some(from), Some(to)) = (number(b, "from"), number(b, "to")) else {
        return Err(wrong("from"));
    };
    if to.saturating_sub(from) > RANGE {
        return Err(Fail::new(
            "files.too_many",
            "These are too many single files. Choose whole folders instead.",
        ));
    }
    let found = (b["list"].as_u64())
        .and_then(|n| LISTS.again(of, n, rows))
        .ok_or_else(changed)?;
    let ids = found.ids(from, to, rows).map_err(filelist::unread)?;
    let ids: Vec<String> = ids.into_iter().map(pick::hex).collect();
    Ok(Response::json(200, &json!({"ids": ids})))
}

/// The list of the last look at a disk, for who may see it.
fn disk(way: Option<&Hold>, b: &Value) -> Result<DiskList, Fail> {
    importjob::list(b["look"].as_u64(), way)
}

/// `POST media/import/list`, `media/import/chosen` and `media/import/ids`
/// `{look, …}`: as `files/list`, `files/chosen` and `files/ids`, of the
/// photos and videos the last look found.
pub fn import_list(way: Option<&Hold>, b: &Value) -> Result<Response, Fail> {
    answer(DISK, b, ask(b)?, &disk(way, b)?, &by_name, &|_| {})
}

pub fn import_chosen(way: Option<&Hold>, b: &Value) -> Result<Response, Fail> {
    counted(DISK, b, &import_picked(&b["picked"])?, &disk(way, b)?)
}

pub fn import_ids(way: Option<&Hold>, b: &Value) -> Result<Response, Fail> {
    range(DISK, b, &disk(way, b)?)
}

pub fn import_picked(v: &Value) -> Result<Picked<Filter>, Fail> {
    picked(v, &by_name)
}

/// A group of a list that only names are searched in.
pub fn by_name(g: &Value) -> Result<Filter, Fail> {
    ask(g).map(Filter::new)
}

/// `GET files/places`: what the side menu offers.
pub fn places() -> Result<Response, Fail> {
    live_files::refresh(false);
    let p = filefound::places(&own()?).map_err(filelist::unread)?;
    let w = notes().load();
    // Where photos can be moved to: the connected phones, then those that
    // only their photos name.
    let mut phones = live_files::connected_phones(&w);
    let named =
        |p: &&filefound::OfDevice| p.kind == DeviceKind::Phone && p.name != whose::OTHER_FILES;
    phones.extend(p.devices.iter().filter(named).map(|p| p.name.clone()));
    let mut had = HashSet::new();
    phones.retain(|d| had.insert(d.clone()));
    Ok(Response::json(
        200,
        &json!({
            "devices": p.devices.iter().map(|p| json!({"name": p.name, "kind": p.kind.word(),
                "files": p.files, "photos": p.photos})).collect::<Vec<_>>(),
            "tags": w.all_tags(), "phones": phones,
            // Is there a place "best"?
            "best": smart_on(),
        }),
    ))
}

/// What was chosen, apart: the photo service's own ids, and files only alpd
/// knows.
#[derive(Default)]
struct Apart {
    assets: Vec<String>,
    own: Vec<PathBuf>,
    /// Chosen only where they were pasted: by that folder's number.
    copies: Vec<(Key, u16)>,
}

impl Apart {
    fn read(p: &Picked<Filter>, rows: &dyn Rows) -> Result<Self, Fail> {
        let mut a = Self::default();
        if !p.is_empty() {
            // A file, and right after it what was pasted of it.
            let mut whole = false;
            rows.each(&mut |_, f| {
                let on = p.takes(&f);
                match f.copy {
                    None => {
                        whole = on;
                        if on {
                            a.take(f);
                        }
                    }
                    Some(n) if on && !whole => a.copies.push((f.key, n)),
                    Some(_) => {}
                }
            })
            .map_err(filelist::unread)?;
        }
        Ok(a)
    }

    /// An error when nothing is chosen.
    fn of(b: &Value, rows: &dyn Rows) -> Result<Self, Fail> {
        Self::some(Self::read(&archive_picked(&b["picked"])?, rows)?)
    }

    fn some(self) -> Result<Self, Fail> {
        if self.files() == 0 {
            return Err(nothing());
        }
        Ok(self)
    }

    /// The chosen files themselves, each once, also those chosen only where
    /// they were pasted.
    fn files_of(b: &Value) -> Result<Self, Fail> {
        let mut a = Self::default();
        live_files::each_picked(&archive_picked(&b["picked"])?, &mut |f| a.take(f))
            .map_err(filelist::unread)?;
        a.some()
    }

    fn take(&mut self, f: File) {
        match (f.asset_id(), f.key) {
            (Some(id), _) | (None, Key::Gallery(id)) => self.assets.push(id),
            (None, Key::Archive(at)) => self.own.push(at),
        }
    }

    fn files(&self) -> usize {
        self.assets.len() + self.own.len()
    }

    fn numbers(&self) -> HashSet<u128> {
        self.assets
            .iter()
            .filter_map(|i| whose::number(i))
            .collect()
    }
}

fn nothing() -> Fail {
    Fail::new("files.none", "Nothing is selected.")
}

fn not_saved(e: std::io::Error) -> Fail {
    eprintln!("alpd: files: a change was not saved: {}", e.kind());
    Fail::new("internal", "This was not saved. Please try again.")
}

/// Files go into the Secret folder now: who changes the lists waits.
fn not_moving() -> Result<(), Fail> {
    if secret_move::working() {
        return Err(Fail::new(
            "secret.move_busy",
            "Files are being moved now. Try again when that is done.",
        ));
    }
    Ok(())
}

/// `POST files/favourite` and `files/archive` `{picked, on}`.
pub fn mark(what: Mark, b: &Value) -> Result<Response, Fail> {
    let on = b["on"]
        .as_bool()
        .ok_or_else(|| Fail::new("request.json", "\"on\" must be true or false."))?;
    not_moving()?;
    let a = Apart::files_of(b)?;
    if !a.assets.is_empty() {
        match what {
            Mark::Favourite => immich::star(&a.assets, on)?,
            Mark::Archive => immich::archive(&a.assets, on)?,
        };
        gallery()
            .note(&a.numbers(), &|p| {
                match what {
                    Mark::Favourite => p.favourite = on,
                    Mark::Archive => p.archived = on,
                }
                true
            })
            .map_err(not_saved)?;
    }
    book().mark(what, &a.own, on).map_err(not_saved)?;
    Ok(Response::json(200, &json!({"files": a.files()})))
}

/// `POST files/rename {id, name}`: another name on the screen and in an
/// export. The file keeps its own on the disk.
pub fn rename(b: &Value) -> Result<Response, Fail> {
    let id = text(b, "id")?
        .and_then(pick::from_hex)
        .ok_or_else(|| wrong("id"))?;
    not_moving()?;
    let new = text(b, "name")?.unwrap_or_default();
    let mut one = None;
    own()?
        .0
        .chosen(&|f| f.id() == id, &mut |f| one = Some(f))
        .map_err(filelist::unread)?;
    let f = one.ok_or_else(|| Fail::new("files.gone", "This file is not there any more."))?;
    let name = marks::good_name(new, &f.name).ok_or_else(|| {
        Fail::new(
            "files.name",
            "This name cannot be used. Use letters, numbers and spaces.",
        )
    })?;
    book().rename(&f.key, &name).map_err(not_saved)?;
    Ok(Response::json(200, &json!({"name": name})))
}

/// alpd learns now which imported files are in the gallery's bin. When the
/// photo service does not say, its next look does (`bin_files::tick`).
fn look_at_the_bin() {
    if let Err(e) = bin_files::look() {
        eprintln!("alpd: files: {}", e.message);
    }
}

/// What went into the bin last, to take it back.
struct Last {
    number: u64,
    what: Apart,
    /// The person's own folders that went with it.
    folders: Vec<(u16, Spot)>,
}
static LAST: Mutex<Option<Last>> = Mutex::new(None);

/// `POST files/trash {picked}`: into the recycle bin. Nothing is lost by it.
/// A file that is chosen only where it was pasted leaves that folder
/// (`taken_out`), and a folder of the person's own goes when it is chosen as
/// a whole.
pub fn trash(b: &Value) -> Result<Response, Fail> {
    not_moving()?;
    let p = archive_picked(&b["picked"])?;
    let a = Apart::read(&p, &own()?)?;
    let mut folders = Vec::new();
    for path in p.whole().filter_map(Filter::whole_folder) {
        folders.extend(book().unmake(&path).map_err(not_saved)?);
    }
    let n = a.files();
    if n == 0 && a.copies.is_empty() && folders.is_empty() {
        return Err(nothing());
    }
    book().take_out(&a.copies, false).map_err(not_saved)?;
    if !a.assets.is_empty() {
        immich::trash_assets(&a.assets)?;
        gallery()
            .note(&a.numbers(), &|_| false)
            .map_err(not_saved)?;
        look_at_the_bin();
    }
    bin_files::put(&a.own).map_err(not_saved)?;
    bin_changed();
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let number = last.as_ref().map_or(0, |l| l.number) + 1;
    let answer = json!({"files": n, "taken_out": a.copies.len(), "undo": number});
    *last = Some(Last {
        number,
        what: a,
        folders,
    });
    Ok(Response::json(200, &answer))
}

/// `POST files/restore {picked}` or `{undo}`: back where they were.
pub fn restore(b: &Value) -> Result<Response, Fail> {
    not_moving()?;
    let a = match b["undo"].as_u64() {
        Some(n) => {
            let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
            let l = last.take_if(|l| l.number == n).ok_or_else(|| {
                Fail::new(
                    "files.no_undo",
                    "This can no longer be undone. Nothing was changed.",
                )
            })?;
            book().make_again(&l.folders).map_err(not_saved)?;
            book().take_out(&l.what.copies, true).map_err(not_saved)?;
            l.what
        }
        None => Apart::of(b, &*bin(true)?)?,
    };
    if !a.assets.is_empty() {
        immich::restore_assets(&a.assets)?;
        look_at_the_bin();
    }
    book()
        .restore(a.own.iter().map(PathBuf::as_path))
        .map_err(not_saved)?;
    bin_changed();
    // The list learns from the photo service which photos are back.
    live_files::refresh(true);
    Ok(Response::json(200, &json!({"files": a.files()})))
}

/// What is in the bin and chosen, when it is still what the person was asked
/// about (`these`, as `files/chosen` gave it).
fn as_asked(b: &Value, rows: &dyn Rows) -> Result<Apart, Fail> {
    let asked = text(b, "these")?.ok_or_else(|| wrong("these"))?;
    let p = archive_picked(&b["picked"])?;
    let (mut a, mut these) = (Apart::default(), These::default());
    rows.each(&mut |_, f| {
        if p.takes(&f) {
            these.add(&f);
            a.take(f);
        }
    })
    .map_err(filelist::unread)?;
    if these.word() != asked {
        return Err(Fail::new(
            "files.bin_changed",
            "The recycle bin changed while you were asked. Nothing was deleted. Look at it again and choose once more.",
        ));
    }
    a.some()
}

pub fn not_deleted() -> Fail {
    Fail::new(
        "files.not_deleted",
        "Not everything could be deleted. What is left is still in the recycle bin.",
    )
}

/// `POST files/delete {picked, these, password}`: what is chosen in the bin
/// goes for good. The password was checked (`live_api`, ADR 0063). `files`:
/// how many are gone; `failed`: how many are not.
pub fn delete(b: &Value) -> Result<Response, Fail> {
    not_moving()?;
    // First of all: what the archive is too busy for is not begun.
    let writing = bin_files::may_write()?;
    let a = as_asked(b, &*bin(true)?)?;
    bin_changed();
    let (mut gone, mut failed) = (0, 0);
    if !a.assets.is_empty() {
        // Imported files: noted now, erased once the service is done.
        bin_files::look()?;
        let (n, why) = immich::delete_what_goes(&a.assets);
        gone += n;
        if let Some(f) = why {
            eprintln!("alpd: recycle bin: {}", f.message);
            failed += a.assets.len() - n;
        }
    }
    let these: HashSet<&Path> = a.own.iter().map(PathBuf::as_path).collect();
    if !these.is_empty() {
        let left = match bin_files::erase(&writing, &|p| these.contains(p)) {
            Ok(s) => s.kept,
            Err(_) => these.len(),
        };
        gone += these.len() - left;
        failed += left;
    }
    bin_changed();
    if gone == 0 {
        return Err(not_deleted());
    }
    Ok(Response::json(
        200,
        &json!({"files": gone, "failed": failed}),
    ))
}

/// Names of one folder that are tried for a new one.
const NEW_NAMES: usize = 1000;

/// The open folder `{place, path}`, from the archive's top on: all files and
/// the devices have folders of their own, the other places only show some.
fn open_folder(b: &Value) -> Result<Vec<String>, Fail> {
    let path = path_names(&b["path"])?;
    match Place::from_word(text(b, "place")?.unwrap_or("all")) {
        Some(Place::All) => Ok(path),
        Some(Place::Device(d)) => Ok(std::iter::once(d).chain(path).collect()),
        _ => Err(wrong("place")),
    }
}

/// The names of the folders in `path`; `None`: there is no such folder.
fn folders_in(path: &[String], a: &Archive) -> Result<Option<HashSet<String>>, Fail> {
    let mut names = HashSet::new();
    let mut there = path.is_empty();
    let mut look = |f: &[String]| {
        if f.starts_with(path) {
            there = true;
            if let Some(n) = f.get(path.len())
                && names.len() < NEW_NAMES * 10
                && !names.contains(n)
            {
                names.insert(n.clone());
            }
        }
    };
    a.marks.made().for_each(&mut look);
    a.each(&mut |f| look(&f.folder()))
        .map_err(filelist::unread)?;
    Ok(there.then_some(names))
}

fn no_folder() -> Fail {
    Fail::new("files.gone", "This folder is not there any more.")
}

/// `POST files/folder {place, path, name}`: a folder of the person's own in
/// the open one, under this name or the first free one after it.
pub fn new_folder(b: &Value) -> Result<Response, Fail> {
    let mut path = open_folder(b)?;
    let name = text(b, "name")?
        .and_then(whose::own_name)
        .ok_or_else(|| wrong("name"))?;
    let had = folders_in(&path, &own()?.0)?.ok_or_else(no_folder)?;
    let name = std::iter::once(name.clone())
        .chain((2..NEW_NAMES).map(|n| format!("{name} {n}")))
        .find(|n| !had.contains(n))
        .ok_or_else(too_many_folders)?;
    path.push(name.clone());
    if !book().make(&path).map_err(not_saved)? {
        return Err(too_many_folders());
    }
    Ok(Response::json(200, &json!({"name": name})))
}

fn too_many_folders() -> Fail {
    Fail::new(
        "files.too_many_folders",
        "There are too many folders here. Use one of them, or delete some.",
    )
}

/// `POST files/paste {picked, place, path}`: these files stand in the open
/// folder as well. They take no more room, and they stay where they are.
pub fn paste(b: &Value) -> Result<Response, Fail> {
    not_moving()?;
    let path = open_folder(b)?;
    let a = own()?;
    folders_in(&path, &a.0)?.ok_or_else(no_folder)?;
    let p = archive_picked(&b["picked"])?;
    let (mut keys, mut there) = (Vec::new(), 0u64);
    let mut few = true;
    live_files::each_picked(&p, &mut |f| {
        if f.folder() == path {
            there += 1;
        } else if keys.len() < marks::COPIES {
            keys.push(f.key);
        } else {
            few = false;
        }
    })
    .map_err(filelist::unread)?;
    if keys.is_empty() && there == 0 {
        return Err(Fail::new(
            "files.gone_copied",
            "The files you copied are not there any more.",
        ));
    }
    let pasted = match few {
        true => book().paste(&keys, &path).map_err(not_saved)?,
        false => None,
    };
    let n = pasted.ok_or_else(|| {
        Fail::new(
            "files.too_many_copies",
            "These are too many files to paste. Paste fewer at a time, or use a tag.",
        )
    })?;
    Ok(Response::json(200, &json!({"files": n})))
}

/// `POST files/tags/rename {tag, name}`.
pub fn rename_tag(b: &Value) -> Result<Response, Fail> {
    let tag = text(b, "tag")?.ok_or_else(|| wrong("tag"))?;
    let name = text(b, "name")?
        .and_then(whose::own_name)
        .ok_or_else(|| wrong("name"))?;
    let all = notes().load().all_tags();
    if (all.iter()).any(|t| t != tag && t.to_lowercase() == name.to_lowercase()) {
        return Err(Fail::new("files.tag_there", "This tag already exists."));
    }
    notes().rename_tag(tag, &name).map_err(not_saved)?;
    Ok(Response::json(200, &json!({"tag": name})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_finder_may_ask() {
        let a = ask(
            &json!({"place": "device:Pixel", "path": ["2026"], "search": " dog ", "kind": "photo",
            "format": "JPG", "year": "2026", "tag": "Family", "sort": "size", "back": true,
            "view": "gallery", "everywhere": true, "day": "2026-12-10", "month": "2026-12"}),
        )
        .unwrap();
        assert_eq!(a.place, Place::Device("Pixel".into()));
        assert_eq!(
            (a.path.as_slice(), a.search.as_str()),
            (&["2026".to_string()][..], "dog")
        );
        assert_eq!(
            (a.kind, a.sort, a.back),
            (Some(Kind::Photo), Sort::Size, true)
        );
        assert_eq!((a.format.as_deref(), a.year), (Some("jpg"), Some(2026)));
        assert_eq!((a.view, a.everywhere), (View::Gallery, true));
        assert_eq!(a.day, Some(Day::parse("2026-12-10")));
        assert_eq!(a.month, Some((2026, 12)));
        assert_eq!(ask(&json!({"day": "none"})).unwrap().day, Some(None));
        assert_eq!(ask(&json!({})).unwrap(), Ask::default());
        for bad in [
            json!({"path": ["..", "etc"]}),
            json!({"path": "Photos"}),
            json!({"place": "secret"}),
            json!({"kind": "all"}),
            json!({"sort": 1}),
            json!({"year": "x"}),
            json!({"day": "2026-13-01"}),
            json!({"view": "list"}),
            json!({"way": "round"}),
            json!({"search": "x".repeat(2000)}),
        ] {
            assert!(ask(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_choice_of_files_is_checked() {
        let ok = json!([["+", "00000000000000ff"], ["+", {"place": "kind:photo"}],
            ["-", "0000000000000001"]]);
        let p = import_picked(&ok).unwrap();
        assert!(p.has(255, |_| false) && p.has(7, |_| true) && !p.has(1, |_| true));
        assert!(import_picked(&json!([])).unwrap().is_empty());
        for bad in [
            json!({}),
            json!([["+"]]),
            json!([["*", "00000000000000ff"]]),
            json!([["+", "../../etc/passwd"]]),
            json!([["+", 255]]),
            json!([["+", {"path": ["..", "x"]}]]),
            json!(vec![json!(["+", {}]); pick::MOST_GROUPS + 1]),
        ] {
            assert!(import_picked(&bad).is_err(), "{bad}");
        }
    }

    struct Few(Vec<File>);
    impl Rows for Few {
        fn each(&self, say: &mut dyn FnMut(u64, File)) -> std::io::Result<()> {
            (self.0.iter().enumerate()).for_each(|(n, f)| say(n as u64, f.clone()));
            Ok(())
        }
        fn at(&self, places: &[u64]) -> std::io::Result<Vec<Option<File>>> {
            Ok(places
                .iter()
                .map(|n| self.0.get(*n as usize).cloned())
                .collect())
        }
        fn lists(&self) -> Vec<Stamp> {
            vec![Stamp::number(self.0.len() as u64)]
        }
    }

    fn told(r: Result<Response, Fail>) -> Value {
        serde_json::from_slice(&r.map_err(|f| f.key).unwrap().body).unwrap()
    }

    fn own(name: &str) -> File {
        File::new(
            Key::Archive(format!("Cameras/{name}").into()),
            name,
            1,
            None,
        )
    }

    fn sent(name: &str, number: u8) -> File {
        let id = format!("00000000-0000-4000-8000-0000000000{number:02}");
        File::new(Key::Gallery(id), name, 1, None)
    }

    /// What the bin holds, as its own list says.
    fn in_bin(files: Vec<File>) -> Few {
        Few(files
            .into_iter()
            .map(|f| File {
                days_left: Some(100),
                ..f
            })
            .collect())
    }

    #[test]
    fn a_delete_for_good_is_what_the_person_was_asked_about() {
        let (a, x) = (own("a.jpg"), own("x.jpg"));
        let before = in_bin(vec![a.clone(), x.clone()]);
        let picked = json!([["+", {"place": "bin"}], ["-", pick::hex(x.id())]]);
        let p = archive_picked(&picked).unwrap();
        let said = told(counted("test-bin", &json!({}), &p, &before));
        assert_eq!(said["files"], 1);
        let b = json!({"picked": picked, "these": said["these"]});
        assert_eq!(as_asked(&b, &before).ok().map(|a| a.own.len()), Some(1));
        let refused = |rows: &Few| as_asked(&b, rows).err().map(|f| f.key);
        // The gallery has the unticked one now, under another number: it
        // would be in "everything in the bin".
        let handed_over = in_bin(vec![a.clone(), sent("x.jpg", 1)]);
        assert_eq!(refused(&handed_over), Some("files.bin_changed"));
        // A phone put more there, or the file was taken back elsewhere.
        let more = in_bin(vec![a.clone(), x.clone(), sent("new.jpg", 2)]);
        assert_eq!(refused(&more), Some("files.bin_changed"));
        assert_eq!(refused(&in_bin(vec![x])), Some("files.bin_changed"));
        // Without what was asked nothing goes.
        let b = json!({"picked": picked});
        assert!(as_asked(&b, &before).is_err());
    }

    #[test]
    fn nothing_is_deleted_while_an_import_works() {
        let _import = bin_files::may_write().ok();
        let b = json!({"picked": [["+", "0000000000000001"]], "these": "1-0000000000000001"});
        assert_eq!(delete(&b).unwrap_err().key, "archive.busy");
    }

    #[test]
    fn a_group_found_by_meaning_is_never_only_the_names() {
        let g = json!({"search": "passport", "smart": true});
        let away = |_: &str| Err(Fail::new("files.smart_away", "no answer"));
        assert_eq!(group(&g, &away).unwrap_err().key, "files.smart_away");
        // By names alone nobody is asked.
        assert!(group(&json!({"search": "passport"}), &away).is_ok());
        // This computer has none: also an error, and not another choice.
        assert_eq!(
            archive_picked(&json!([["-", g]])).unwrap_err().key,
            "files.no_smart"
        );
        // One that only its meaning finds is ticked on the page.
        let photo = sent("IMG_1.jpg", 1);
        let ids: HashSet<u128> = photo.asset().into_iter().collect();
        let found = Arc::new(ids);
        let by_meaning = |g: &Value| group(g, &|_: &str| Ok(found.clone()));
        let b = json!({"picked": [["+", g]], "view": "gallery"});
        let rows = Few(vec![photo]);
        let r = answer(
            "test-smart",
            &b,
            ask(&b).unwrap(),
            &rows,
            &by_meaning,
            &|_| {},
        );
        assert_eq!(told(r)["files"][0]["on"], true);
    }

    #[test]
    fn the_screen_gets_pages_and_knows_when_the_list_is_another() {
        let file = |n: usize| File {
            device: "Pixel".into(),
            ..File::new(
                Key::Gallery(format!("g{n}")),
                format!("{n}.jpg"),
                2,
                Day::parse("2026-12-01"),
            )
        };
        let rows = Few((0..450).map(file).collect());
        let at = json!({"path": ["Pixel", "2026", "12 December", "2026-12-01"], "sort": "name",
            "picked": [["+", {"path": ["Pixel"]}], ["-", pick::hex(file(1).id())]]});
        let v = told(answer(
            "test",
            &at,
            ask(&at).unwrap(),
            &rows,
            &by_name,
            &|_| {},
        ));
        assert_eq!(v["shown"], 450);
        assert_eq!(v["files"].as_array().unwrap().len(), filefound::PAGE);
        assert_eq!(
            (&v["files"][0]["on"], &v["files"][1]["on"]),
            (&json!(true), &json!(false))
        );
        assert_eq!(v["total"]["kinds"]["photo"], 450);
        let next = json!({"list": v["list"], "from": 400});
        let v2 = told(answer(
            "test",
            &next,
            Ask::default(),
            &rows,
            &by_name,
            &|_| {},
        ));
        assert_eq!(v2["files"].as_array().unwrap().len(), 50);
        assert_eq!(v2["files"][0]["name"], "400.jpg");
        let some = json!({"list": v["list"], "from": 3, "to": 6});
        assert_eq!(
            told(range("test", &some, &rows))["ids"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        let far = json!({"list": v["list"], "from": 0, "to": RANGE + 1});
        assert_eq!(
            range("test", &far, &rows).unwrap_err().key,
            "files.too_many"
        );
        // A day and how much of it is chosen.
        let g = json!({"view": "gallery"});
        let v = told(answer(
            "test",
            &g,
            ask(&g).unwrap(),
            &rows,
            &by_name,
            &|_| {},
        ));
        assert_eq!(v["days"], json!([["2026-12-01", 450]]));
        assert_eq!(v["shapes"].as_str().unwrap().len(), 450);
        let p = import_picked(&at["picked"]).unwrap();
        let b = json!({"list": v["list"], "lines": true});
        let v = told(counted("test", &b, &p, &rows));
        assert_eq!((&v["files"], &v["days"]), (&json!(449), &json!([449])));
        assert_eq!(v["lines"][0]["files"], 449);
        // Another list has the place by now.
        let other = Few(Vec::new());
        let gone = answer("test", &next, Ask::default(), &other, &by_name, &|_| {});
        assert_eq!(gone.unwrap_err().key, "files.changed");
    }
}
