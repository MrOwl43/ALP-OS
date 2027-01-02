// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Files page's side in alpd (feature `archive_files`): the archive's
//! own files as `alp_live::filelist` arranges them, and a picture or the
//! text of one of them. Read only, for the signed-in console.
//!
//! The gallery's photos come from a list of our own that is kept up to date
//! when the page is used (`gallerylist`): the page shows what the list has
//! and never waits for the photo service.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use alp_live::fail::{Fail, display_safe};
use alp_live::filelist::{self, Ask, Filter, Key, Kind, Sort};
use alp_live::gallerylist::{Asset, List};
use alp_live::pick::{self, Picked};
use alp_live::secret::Hold;
use alp_live::whose::{self, Notes, Who};
use alp_live::{archive, export, immich, import, importjob, index, layout, live, pairing};
use serde_json::{Value, json};

use crate::console::{Request, Response};
use crate::live_media::{
    CHUNK, TEXT_MAX, byte_range, content_type, dest_ok, file_headers, path_names, query_param,
    small_picture,
};

/// The gallery is asked for changes at most this often.
const FRESH: Duration = Duration::from_secs(30);
/// And one that does not answer at most this often.
const AWAY: Duration = Duration::from_secs(5);
/// Read whole again at most this often when the numbers do not agree.
const AGAIN: Duration = Duration::from_secs(3600);
const AGAIN_FAILED: Duration = Duration::from_secs(300);
/// Changes from a little before the last look come again, so none is lost.
const OVERLAP: u64 = 300;
/// A picture straight from the archive is read up to this size.
const PICTURE_MAX: u64 = 32 << 20;

#[derive(Default)]
struct Reading {
    /// The gallery is being read; so many photos so far on the first time.
    now: Option<u64>,
    looked: Option<Instant>,
    /// When the last good look began, and the last bad one with why.
    good: Option<Instant>,
    bad: Option<(Instant, String)>,
    whole: Option<Instant>,
    /// The photo service did not answer then: not asked at once again.
    away: Option<Instant>,
    /// Our number and the gallery's differed at the last look too.
    differs: bool,
}

static READING: Mutex<Reading> = Mutex::new(Reading {
    now: None,
    looked: None,
    good: None,
    bad: None,
    whole: None,
    away: None,
    differs: false,
});

fn reading() -> std::sync::MutexGuard<'static, Reading> {
    READING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn gallery() -> List {
    List::new(&index::path("alp"))
}

/// Which phone the photos came from, beside the list (ADR 0077).
fn notes() -> Notes {
    Notes::new(&index::path("alp"))
}

/// When a photo a phone sent last arrived, as RFC 3339.
pub fn last_upload() -> Option<String> {
    let at = notes().last_sent()?;
    Some(alp_live::live::rfc3339_ago(
        whose::unix_now().saturating_sub(at),
    ))
}

/// What a paired phone calls itself; an iPhone's model is only a number
/// ("iPhone15,2"), then its name.
fn own_words(d: &pairing::Device) -> String {
    let model = d.model.trim();
    let words = if model.is_empty() || model.contains(',') {
        d.name.trim()
    } else {
        model
    };
    // It names a folder: "SM-G991B/DS" cannot.
    layout::clean_name(words, "")
}

/// The phone that sends an upload.
fn sender(w: &Who) -> Option<String> {
    let n = match w {
        Who::Serial(s) => pairing::devices()
            .iter()
            .find(|d| d.serial == *s)
            .map(own_words),
        Who::Session(h) => {
            // The same phone sends many: asked once.
            static SEEN: Mutex<BTreeMap<String, Option<String>>> = Mutex::new(BTreeMap::new());
            let mut seen = SEEN
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mark = whose::mark(h);
            if let Some(n) = seen.get(&mark) {
                return n.clone();
            }
            let lines: Vec<String> = h.lines().map(str::to_string).collect();
            let n = immich::sender(&lines).map(|n| layout::clean_name(&n, ""));
            if seen.len() > 500 {
                seen.clear();
            }
            // Not answered: asked again with its next photo.
            if n.is_some() {
                seen.insert(mark, n.clone());
            }
            n
        }
    };
    n.filter(|n| !n.is_empty())
}

/// Every phone that was ever connected. Two of one name are two: nothing is
/// guessed then. Only a phone's own sign-ins, in one name, are one.
fn phones_ever() -> Option<Vec<String>> {
    let all: Vec<String> = pairing::devices().iter().map(own_words).collect();
    let open = (immich::unpaired_phones()?.iter())
        .map(|n| layout::clean_name(n, ""))
        .collect();
    Some(phones_of(all, open))
}

fn phones_of(paired: Vec<String>, open: Vec<String>) -> Vec<String> {
    let mut all = paired;
    all.retain(|n| !n.is_empty());
    let mut had: std::collections::BTreeSet<String> =
        all.iter().map(|n| n.to_lowercase()).collect();
    all.extend((open.into_iter()).filter(|n| !n.is_empty() && had.insert(n.to_lowercase())));
    all
}

/// `GET phone/sent`: nginx tells of an upload that begins (never a phone;
/// `console::phone_allows`). Its answer does not matter to the upload.
pub fn sent(req: &Request) -> Response {
    let head = |k: &str| req.header(k).filter(|v| !v.is_empty());
    let who = match head("x-alp-serial") {
        Some(s) => Some(Who::Serial(s.to_string())),
        None => {
            let mut lines = zeroize::Zeroizing::new(String::new());
            for k in [
                "authorization",
                "x-immich-user-token",
                "x-immich-session-token",
                "cookie",
            ] {
                if let Some(v) = head(k) {
                    lines.push_str(&format!("{k}: {v}\n"));
                }
            }
            (!lines.is_empty()).then_some(Who::Session(lines))
        }
    };
    match (head("x-alp-request"), who) {
        (Some(id), Some(who)) => whose::began(id, who, sender, notes),
        // Nobody signed in: nothing to remember, but nginx writes a line
        // about it, and its file must stay small (it is in memory).
        _ => whose::look_if_free(sender, &notes()),
    }
    Response::json(200, &json!({}))
}

pub fn catalog() -> PathBuf {
    index::path("alp/files.catalog")
}

/// Every file of the archive.
pub fn each(say: &mut dyn FnMut(filelist::File)) -> std::io::Result<()> {
    filelist::each(&catalog(), &gallery(), &notes().load(), say)
}

/// Bring the gallery's list up to date, beside. `again`: however new the
/// last look is. `false`: the photo service is not there to ask.
fn refresh(again: bool) -> bool {
    {
        let mut r = reading();
        if r.now.is_some() || (!again && r.looked.is_some_and(|t| t.elapsed() < FRESH)) {
            return true;
        }
        if !again && r.away.is_some_and(|t| t.elapsed() < AWAY) {
            return false;
        }
        r.now = Some(0);
    }
    // Not under the lock: every page asks here (audit K007-02).
    if !immich::ping() {
        let mut r = reading();
        r.now = None;
        r.away = Some(Instant::now());
        return false;
    }
    std::thread::spawn(|| {
        let began = Instant::now();
        let res = alp_live::job::caught(read_gallery)
            .unwrap_or_else(|| Err("it stopped because of an error".into()));
        let mut r = reading();
        r.now = None;
        r.looked = Some(Instant::now());
        match res {
            Ok(()) => r.good = Some(began),
            Err(e) => {
                eprintln!("alpd: files: the gallery's list was not read: {e}");
                r.bad = Some((began, e));
            }
        }
    });
    true
}

/// Wait until the whole list as of now is here: an export takes nothing
/// from a part of it. `stop`: asked while waiting.
fn whole_list(stop: &dyn Fn() -> bool) -> Result<(), String> {
    let asked = Instant::now();
    loop {
        if stop() {
            return Err("stopped".into());
        }
        {
            let r = reading();
            if r.good.is_some_and(|t| t >= asked) {
                return Ok(());
            }
            if let Some((_, e)) = r.bad.as_ref().filter(|(t, _)| *t >= asked) {
                return Err(e.clone());
            }
        }
        // A look that began before the person asked may miss the newest
        // photos: after it, another one.
        if !refresh(true) {
            return Err("the photo service is not running".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The gallery's list is being read for the first time (long for a large
/// one). Later looks only read what changed.
pub fn reading_first() -> bool {
    let now = reading().now.is_some();
    now && !gallery().complete()
}

fn read_gallery() -> Result<(), String> {
    let l = gallery();
    let now = live::rfc3339_ago(OVERLAP);
    let mut ask = |q: Value| immich::search_assets(&q);
    whose::look(sender, &notes());
    let mut whose = notes().reading(&phones_ever);
    let mut see = |a: &Asset, at: Option<u64>| whose.see(a, at);
    let mut changes = l.read_changes(&now, &mut ask, &mut see)?;
    if whose.whole {
        // Whose the photos from before are, is found once in all of them.
        changes = false;
    }
    let done = |w: whose::Reading| w.done().map_err(|e| e.to_string());
    if changes {
        // Deleted for good, or moved to the gallery's locked folder: those
        // are in no list of changes, only the numbers tell.
        let differs = immich::asset_count().is_some_and(|n| l.count().map_or(true, |c| n != c));
        let mut r = reading();
        if differs && r.differs && r.whole.is_none_or(|t| t.elapsed() > AGAIN) {
            changes = false;
        }
        r.differs = differs;
    }
    if changes {
        return done(whose);
    }
    let mut see = |a: &Asset, at: Option<u64>| whose.see(a, at);
    let read = l.read_all(&now, &mut ask, &mut see, &mut |n| {
        // Only for a look of `refresh`: who else reads (`fresh`) never
        // ends a count, and a count left over stops every later look.
        if let Some(m) = reading().now.as_mut() {
            *m = n;
        }
        index::is_open() && archive::is_open()
    });
    // One that failed is made again much sooner than a good one (K007-07).
    let now = Instant::now();
    reading().whole = match &read {
        Ok(_) => Some(now),
        Err(_) => now.checked_sub(AGAIN - AGAIN_FAILED),
    };
    read?;
    done(whose)
}

fn text<'a>(b: &'a Value, k: &str) -> Result<Option<&'a str>, Fail> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_str()
            .filter(|s| s.len() <= 1000)
            .map(Some)
            .ok_or_else(|| Fail::new("request.json", format!("\"{k}\" must be a short text."))),
    }
}

/// What a page (or an export) asks for.
pub fn ask(b: &Value) -> Result<Ask, Fail> {
    let wrong = |k: &str| Fail::new("request.json", format!("\"{k}\" is not known."));
    Ok(Ask {
        path: match b.get("path") {
            None | Some(Value::Null) => Vec::new(),
            Some(p) => path_names(p)?,
        },
        search: text(b, "search")?.unwrap_or_default().to_string(),
        kind: text(b, "kind")?
            .map(|w| Kind::from_word(w).ok_or_else(|| wrong("kind")))
            .transpose()?,
        format: text(b, "format")?.map(str::to_ascii_lowercase),
        device: text(b, "device")?.map(str::to_string),
        sort: text(b, "sort")?
            .map(|w| Sort::from_word(w).ok_or_else(|| wrong("sort")))
            .transpose()?
            .unwrap_or_default(),
        offset: b
            .get("offset")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0),
        flat: b["flat"] == true,
        pictures: b["pictures"] == true,
        dirs: b["dirs"] == true,
    })
}

/// The groups of a choice, each what a filter asks.
fn groups<G>(v: &Value, read: &dyn Fn(&Value) -> Result<G, Fail>) -> Result<Vec<G>, Fail> {
    let list = match v {
        Value::Null => return Ok(Vec::new()),
        v => v
            .as_array()
            .filter(|a| a.len() <= pick::MOST_GROUPS)
            .ok_or_else(|| Fail::new("request.json", "\"groups\" must be a short list."))?,
    };
    list.iter().map(read).collect()
}

/// What was chosen one by one: `{files: [id], groups: [filter],
/// except: [[id, groups before]]}`.
fn picked<G>(v: &Value, read: &dyn Fn(&Value) -> Result<G, Fail>) -> Result<Picked<G>, Fail> {
    let wrong = || Fail::new("request.json", "\"picked\" is not a choice of files.");
    let list = |k: &str| match &v[k] {
        Value::Null => Ok(&[][..]),
        v => v
            .as_array()
            .filter(|a| a.len() <= pick::MOST)
            .map(Vec::as_slice)
            .ok_or_else(wrong),
    };
    let id = |v: &Value| v.as_str().and_then(pick::from_hex).ok_or_else(wrong);
    if !v.is_object() {
        return Err(wrong());
    }
    Ok(Picked {
        files: list("files")?.iter().map(id).collect::<Result<_, _>>()?,
        groups: groups(&v["groups"], read)?,
        except: list("except")?
            .iter()
            .map(|e| {
                let n = e[1].as_u64().and_then(|n| usize::try_from(n).ok());
                Ok((id(&e[0])?, n.ok_or_else(wrong)?))
            })
            .collect::<Result<_, Fail>>()?,
    })
}

fn filter(b: &Value) -> Result<Filter, Fail> {
    ask(b).map(Filter::new)
}

/// What an export copies: what a search finds, or what was chosen one by
/// one.
enum Wanted {
    Found(Ask),
    Picked(Picked<Filter>),
}

impl Wanted {
    fn read(b: &Value) -> Result<Self, Fail> {
        match b.get("picked") {
            None | Some(Value::Null) => ask(b).map(Self::Found),
            Some(p) => picked(p, &filter).map(Self::Picked),
        }
    }

    fn each(&self, say: &mut dyn FnMut(filelist::File)) -> std::io::Result<()> {
        match self {
            Self::Found(a) => filelist::found(a, &mut |s| each(s), say),
            Self::Picked(p) if p.is_empty() => Ok(()),
            Self::Picked(p) => each(&mut |f| {
                if p.has(f.id(), |g| g.finds(&f)) {
                    say(f);
                }
            }),
        }
    }

    /// How many files that is, and how much. A live photo is two files;
    /// `shown`: as the page counts them.
    fn sum(&self) -> std::io::Result<(u64, u64, u64)> {
        let (mut n, mut bytes, mut shown) = (0, 0, 0);
        self.each(&mut |f| {
            n += 1 + u64::from(f.live.is_some());
            shown += 1;
            bytes += f.size;
        })?;
        Ok((n, bytes, shown))
    }
}

/// What the picker's filters ask of a disk (Import).
fn wish(b: &Value) -> Result<import::Wish, Fail> {
    Ok(import::Wish {
        folder: match b.get("folder") {
            None | Some(Value::Null) => None,
            Some(n) => Some(
                n.as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| Fail::new("request.json", "\"folder\" must be a number."))?,
            ),
        },
        format: text(b, "format")?.map(str::to_ascii_lowercase),
        words: text(b, "search")?
            .unwrap_or_default()
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect(),
    })
}

/// `POST media/import/list {folder, format, search, offset, groups}`: one
/// page of the photos and videos the last look found, for the picker.
pub fn import_list(way: Option<&Hold>, b: &Value) -> Result<Response, Fail> {
    let offset = b["offset"].as_u64().unwrap_or(0);
    let p = importjob::list(
        b["look"].as_u64(),
        &wish(b)?,
        &groups(&b["groups"], &wish)?,
        offset,
        way,
    )?;
    let days = importjob::Days::default();
    days.learn(p.rows.iter().map(|r| r.date));
    let files: Vec<Value> = p
        .rows
        .iter()
        .map(|r| {
            let names: Vec<_> = r.path.iter().map(|n| n.to_string_lossy()).collect();
            let (name, dir) = names.split_last().map_or(("", &[][..]), |(n, d)| (&**n, d));
            // Only names the screen can say back: others have no picture.
            let at: Option<Vec<&str>> = r.path.iter().map(|n| n.to_str()).collect();
            json!({"id": pick::hex(r.id), "name": display_safe(name, 200),
                "folder": dir.iter().map(|n| display_safe(n, 80)).collect::<Vec<_>>(),
                "kind": Kind::of(name).word(), "size_bytes": r.size,
                "day": days.day(r.date).day_folder(),
                "group": r.group, "path": at})
        })
        .collect();
    let next = offset + files.len() as u64;
    Ok(Response::json(
        200,
        &json!({"files": files, "all": p.all, "bytes": p.bytes, "more": next < p.all,
            "offset": offset, "next": next, "formats": p.formats}),
    ))
}

/// `POST media/import/sum {picked}`: how many photos and videos that is.
pub fn import_sum(way: Option<&Hold>, b: &Value) -> Result<Response, Fail> {
    let (files, bytes) = importjob::sum(b["look"].as_u64(), &import_picked(&b["picked"])?, way)?;
    Ok(Response::json(
        200,
        &json!({"files": files, "bytes": bytes}),
    ))
}

pub fn import_picked(v: &Value) -> Result<Picked<import::Wish>, Fail> {
    picked(v, &wish)
}

/// A file as the screen gets it and gives it back.
pub fn key(k: &Key) -> Value {
    match k {
        Key::Gallery(id) => json!({"gallery": id}),
        Key::Archive(at) => match at.iter().map(|n| n.to_str()).collect::<Option<Vec<_>>>() {
            Some(names) => json!({"at": names}),
            None => Value::Null,
        },
    }
}

/// Bring the gallery's list up to date now, for who needs it before going
/// on (a move into the Secret folder).
pub fn fresh() -> Result<(), String> {
    if !immich::ping() {
        return Err("the photo service is not running".into());
    }
    read_gallery()
}

/// `POST files/list {path, search, kind, format, device, sort, offset}`.
pub fn list(b: &Value) -> Result<Response, Fail> {
    let a = ask(b)?;
    let groups = groups(&b["groups"], &filter)?;
    refresh(false);
    let p = filelist::page(&a, &mut |say| each(say)).map_err(filelist::unread)?;
    // The picker shows a small picture of each: which of the archive's own
    // files does the gallery have one of?
    let ids = if a.flat {
        let at: Vec<&Path> = p
            .files
            .iter()
            .filter_map(|f| match &f.key {
                Key::Archive(at) => Some(at.as_path()),
                Key::Gallery(_) => None,
            })
            .collect();
        gallery().ids_of(&at).unwrap_or_else(|e| {
            eprintln!("alpd: files: the list of phone photos was not read: {e}");
            Default::default()
        })
    } else {
        Default::default()
    };
    let mut v = shown(&a, Path::new(archive::FILES_MNT), &p, &|f, v| {
        v["id"] = pick::hex(f.id()).into();
        if a.flat {
            v["group"] = pick::last_group(&groups, |g| g.finds(f)).into();
            v["folder"] = f.folder().into();
            if let Key::Archive(at) = &f.key
                && let Some(id) = ids.get(at)
            {
                v["small"] = json!({"gallery": id});
            }
        }
    });
    let now = reading().now;
    // Where photos can be moved to: the connected phones, then those that
    // only their photos name.
    let w = notes().load();
    let mut phones: Vec<String> = pairing::devices()
        .iter()
        .filter(|d| !d.revoked)
        .map(|d| w.folder(&own_words(d)))
        .collect();
    let named = p.devices.iter().zip(&p.device_kinds);
    phones.extend(
        named
            .filter(|(d, k)| **k == filelist::DeviceKind::Phone && *d != whose::OTHER_FILES)
            .map(|(d, _)| d.clone()),
    );
    let mut had = std::collections::BTreeSet::new();
    phones.retain(|d| had.insert(d.clone()));
    v["phones"] = json!(phones);
    v["tags"] = json!(w.all_tags().into_iter().take(20).collect::<Vec<_>>());
    // The first reading of a gallery: the list is still growing.
    v["reading"] = json!(now.filter(|_| !gallery().complete()));
    Ok(Response::json(200, &v))
}

/// One page of the files `each` gives; those with a place are below `root`.
pub fn page(a: &Ask, root: &Path, each: filelist::Each) -> Result<Value, Fail> {
    let p = filelist::page(a, each).map_err(filelist::unread)?;
    Ok(shown(a, root, &p, &|_, _| {}))
}

/// A page as the screen reads it; `more` adds to a file what else it asks.
fn shown(
    a: &Ask,
    root: &Path,
    p: &filelist::Page,
    more: &dyn Fn(&filelist::File, &mut Value),
) -> Value {
    let files: Vec<Value> = p
        .files
        .iter()
        // The person may have deleted it since.
        .filter(|f| match &f.key {
            // One that only cannot be looked at now is still there.
            Key::Archive(at) => !std::fs::symlink_metadata(root.join(at))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
            Key::Gallery(_) => true,
        })
        .map(|f| {
            let mut v = json!({"name": f.name, "kind": f.kind.word(), "size_bytes": f.size,
                "day": f.day.map(layout::Day::day_folder), "device": f.device,
                "tags": f.tags, "usual": whose::folder_of(&f.name),
                "folder": f.folder(), "key": key(&f.key)});
            more(f, &mut v);
            v
        })
        .collect();
    json!({
        "folders": p.folders.iter().map(|(n, c)| json!({"name": n, "files": c})).collect::<Vec<_>>(),
        "files": files, "all": p.all, "bytes": p.bytes, "more": p.more,
        "offset": a.offset, "next": a.offset + p.files.len(),
        "formats": p.formats, "devices": p.devices,
        "device_files": p.device_files,
        "device_kinds": p.device_kinds.iter().map(|k| k.word()).collect::<Vec<_>>(),
        "dirs": p.dirs,
    })
}

/// How many files these find, and how much that is.
pub fn sum(a: &Ask, each: filelist::Each) -> std::io::Result<(u64, u64)> {
    let (mut n, mut bytes) = (0u64, 0u64);
    filelist::found(a, each, &mut |f| {
        // A live photo is two files.
        n += 1 + u64::from(f.live.is_some());
        bytes += f.size;
    })?;
    Ok((n, bytes))
}

/// Are phone photos among what may be wanted? Not from these folders and
/// kinds, so those can be exported also while the gallery does not run.
fn needs_gallery(w: &Wanted) -> bool {
    // No account in the gallery: no phone ever backed up to it.
    if immich::family_key().is_none() {
        return false;
    }
    let Wanted::Found(a) = w else {
        return true;
    };
    let folder = a.path.first().map(String::as_str);
    let own = [
        layout::IMPORTED,
        Kind::Document.folder(),
        Kind::Other.folder(),
    ];
    !folder.is_some_and(|f| own.contains(&f))
        && !matches!(a.kind, Some(Kind::Document | Kind::Other))
}

/// `POST files/export/find {path, search, kind, device}` or `{picked}`: what
/// an export would copy. `chosen`: as the page counts. `reading`: the list of
/// phone photos is not whole yet, the numbers are only so far.
pub fn export_find(b: &Value) -> Result<Response, Fail> {
    let w = Wanted::read(b)?;
    refresh(false);
    let reading = needs_gallery(&w) && !gallery().complete();
    let (files, bytes, chosen) = w.sum().map_err(filelist::unread)?;
    if matches!(w, Wanted::Picked(_)) {
        return Ok(Response::json(
            200,
            &json!({"files": files, "bytes": bytes, "chosen": chosen, "reading": reading}),
        ));
    }
    let mut devices = std::collections::BTreeSet::new();
    each(&mut |f| {
        if devices.len() < 200 && !devices.contains(&f.device) {
            devices.insert(f.device);
        }
    })
    .map_err(filelist::unread)?;
    Ok(Response::json(
        200,
        &json!({"files": files, "bytes": bytes, "devices": devices, "reading": reading}),
    ))
}

/// `POST files/export/start {media, path, search, kind, device}` or
/// `{media, picked}`: copy every file these find to the disk `media`.
pub fn export_start(b: &Value) -> Result<Response, Fail> {
    let media = text(b, "media")?
        .ok_or_else(|| Fail::new("request.json", "\"media\" is missing."))?
        .to_string();
    let w = std::sync::Arc::new(Wanted::read(b)?);
    // Counted and copied from the whole list only: the copy waits for it.
    let all = if needs_gallery(&w) {
        let w = w.clone();
        export::All::Later(Box::new(move |stop| {
            whole_list(stop)?;
            let (files, bytes, _) = w.sum().map_err(|e| e.to_string())?;
            Ok((files, bytes))
        }))
    } else {
        let (files, bytes, _) = w.sum().map_err(filelist::unread)?;
        export::All::Known(files, bytes)
    };
    export::start(
        &media,
        all,
        Box::new(move |copy| {
            let mut go_on = true;
            w.each(&mut |f| {
                go_on = go_on && copy(f);
            })
        }),
        None,
    )?;
    Ok(Response::json(202, &json!({})))
}

/// The photos and videos among what was chosen, as [`Notes`] knows them. An
/// imported file keeps the place it has on the disk, as all others do.
fn chosen(b: &Value) -> Result<Vec<String>, Fail> {
    let mut ids = Vec::new();
    Wanted::read(b)?
        .each(&mut |f| match f.key {
            Key::Gallery(id) => ids.push(id),
            Key::Archive(at) if matches!(f.kind, Kind::Photo | Kind::Video) => {
                ids.push(whose::id_of(&at));
            }
            Key::Archive(_) => {}
        })
        .map_err(filelist::unread)?;
    if ids.is_empty() {
        return Err(Fail::new("files.none", "No photo was selected."));
    }
    Ok(ids)
}

fn named(b: &Value, k: &str) -> Result<String, Fail> {
    text(b, k)?
        .and_then(whose::own_name)
        .ok_or_else(|| Fail::new("request.json", format!("\"{k}\" is missing.")))
}

fn noted(r: std::io::Result<u64>, n: usize) -> Result<Response, Fail> {
    let undo = r.map_err(|e| {
        eprintln!("alpd: files: a change was not saved: {}", e.kind());
        Fail::new("internal", "This was not saved. Please try again.")
    })?;
    Ok(Response::json(200, &json!({"files": n, "undo": undo})))
}

/// `POST files/place {picked, device, folder}`: these photos stand under
/// that device, in that folder. The photos themselves are not touched.
pub fn move_to(b: &Value) -> Result<Response, Fail> {
    let device = text(b, "device")?
        .filter(|d| !d.is_empty() && layout::clean_name(d, "") == **d && *d != whose::OTHER_FILES)
        .ok_or_else(|| Fail::new("request.json", "\"device\" is not a phone."))?
        .to_string();
    let folder = named(b, "folder")?;
    let ids = chosen(b)?;
    noted(notes().put(&ids, &device, &folder), ids.len())
}

/// `POST files/tag {picked, tag}`.
pub fn tag(b: &Value) -> Result<Response, Fail> {
    let tag = named(b, "tag")?;
    let ids = chosen(b)?;
    noted(notes().tag(&ids, &tag), ids.len())
}

/// `POST files/undo {undo}`: takes the last of the two back.
pub fn undo(b: &Value) -> Result<Response, Fail> {
    let n = b["undo"].as_u64().unwrap_or(0);
    match notes().undo(n) {
        Ok(true) => Ok(Response::json(200, &json!({}))),
        Ok(false) => Err(Fail::new(
            "files.no_undo",
            "This can no longer be undone. Nothing was changed.",
        )),
        Err(_) => Err(Fail::new(
            "internal",
            "This was not saved. Please try again.",
        )),
    }
}

fn no_view() -> Fail {
    Fail::new("media.type", "This kind of file cannot be opened here.")
}

fn send(content_type: &'static str, body: Vec<u8>) -> Response {
    Response {
        status: 200,
        content_type,
        headers: file_headers(body.len() as u64, None),
        body,
    }
}

/// `GET files/view?gallery=<id>` or `?at=<JSON list>`: a picture of a photo
/// or video, or the beginning of a text.
pub fn view(req: &Request) -> Result<Response, Fail> {
    if !dest_ok(req) {
        return Err(Fail::new(
            "request.forbidden",
            "This request is only allowed from the ALPArchive screen.",
        ));
    }
    let small = query_param(&req.query, "small").is_some();
    if let Some(id) = query_param(&req.query, "gallery") {
        let (ct, body) = if small {
            immich::asset_small(&id)?
        } else {
            immich::asset_preview(&id)?
        };
        return Ok(send(ct, body));
    }
    let at = query_param(&req.query, "at")
        .and_then(|p| serde_json::from_str::<Value>(&p).ok())
        .ok_or_else(no_view)
        .and_then(|v| place(&v))?;
    archive_view(&at, small)
}

/// The video last played from the gallery and where it is in the photo
/// service's store: a video is read in many ranges, the service is asked
/// once.
static PLAYING: Mutex<Option<(String, PathBuf)>> = Mutex::new(None);

/// `GET files/play?gallery=<id>` or `?at=<JSON list>` with `Range`: a video
/// of the archive for the large preview, in byte ranges of at most
/// [`CHUNK`], never read whole into memory (demo 0.35 video playback).
/// Read only; only videos, by an allow-list of extensions; only from the
/// person's own folders or the photo service's store.
pub fn play(req: &Request) -> Result<Response, Fail> {
    if !dest_ok(req) {
        return Err(Fail::new(
            "request.forbidden",
            "This request is only allowed from the ALPArchive screen.",
        ));
    }
    let (root, at) = if let Some(id) = query_param(&req.query, "gallery") {
        let known = lock_playing().clone().filter(|(i, _)| *i == id);
        let at = match known {
            Some((_, at)) => at,
            None => {
                let (name, at) = immich::asset_file(&id).ok_or_else(no_view)?;
                video_type(&name)?;
                *lock_playing() = Some((id, at.clone()));
                at
            }
        };
        (Path::new(immich::ORIGINALS), at)
    } else {
        let at = query_param(&req.query, "at")
            .and_then(|p| serde_json::from_str::<Value>(&p).ok())
            .ok_or_else(no_view)
            .and_then(|v| place(&v))?;
        (Path::new(archive::FILES_MNT), at)
    };
    let ct = video_type(&at.file_name().unwrap_or_default().to_string_lossy())?;
    let unreadable = |e: std::io::Error| {
        eprintln!("alpd: files: video not readable: {}", e.kind());
        Fail::new("media.unreadable", "This file could not be read.")
    };
    let mut f = import::open_file(root, &at).map_err(unreadable)?;
    let size = f.metadata().map_err(unreadable)?.len();
    ranged(&mut f, ct, size, req.header("range")).map_err(unreadable)
}

fn lock_playing() -> std::sync::MutexGuard<'static, Option<(String, PathBuf)>> {
    PLAYING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The content type of a video the screen plays, from its name only.
fn video_type(name: &str) -> Result<&'static str, Fail> {
    content_type(name)
        .filter(|c| c.starts_with("video/"))
        .ok_or_else(no_view)
}

/// One range of `f` (`Range` is needed past [`CHUNK`]): 206 with the range,
/// 200 with a small file whole, 416 for a range that is not there.
fn ranged(
    f: &mut (impl Read + std::io::Seek),
    ct: &'static str,
    size: u64,
    range: Option<&str>,
) -> std::io::Result<Response> {
    let range = match byte_range(range, size, CHUNK) {
        Ok(r) => r,
        Err(()) => {
            let mut r =
                Response::error(416, "media.range", "That part of the file does not exist.");
            r.headers.push(("Content-Range", format!("bytes */{size}")));
            return Ok(r);
        }
    };
    let (start, len) = match range {
        Some((s, e)) => (s, e - s + 1),
        None if size <= CHUNK => (0, size),
        None => {
            let mut r = Response::error(416, "media.range", "Ask for this file in parts.");
            r.headers.push(("Content-Range", format!("bytes */{size}")));
            return Ok(r);
        }
    };
    f.seek(std::io::SeekFrom::Start(start))?;
    let mut body = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    f.take(len).read_to_end(&mut body)?;
    Ok(Response {
        status: if range.is_some() { 206 } else { 200 },
        content_type: ct,
        headers: file_headers(size, range),
        body,
    })
}

/// `GET files/info?gallery=<id>` or `?at=<JSON list>`: what the photo
/// service read of a photo or video (its size in pixels, length, camera
/// and place) for the information panel; `{}` when it has nothing.
pub fn info(req: &Request) -> Result<Response, Fail> {
    let id = match query_param(&req.query, "gallery") {
        Some(id) => Some(id),
        None => {
            let at = query_param(&req.query, "at")
                .and_then(|p| serde_json::from_str::<Value>(&p).ok())
                .ok_or_else(no_view)
                .and_then(|v| place(&v))?;
            let name = at.file_name().unwrap_or_default().to_string_lossy();
            matches!(Kind::of(&name), Kind::Photo | Kind::Video)
                .then(|| gallery().id_of(&at).ok())
                .flatten()
                .flatten()
        }
    };
    let facts = id.and_then(|id| immich::asset_facts(&id));
    Ok(Response::json(200, &facts.unwrap_or_else(|| json!({}))))
}

/// A picture of one file of the archive's list; never one of the Secret
/// folder, whose files are on no list outside it.
pub fn picture(k: &Key) -> Result<Response, Fail> {
    match k {
        Key::Gallery(id) => immich::asset_preview(id).map(|(ct, body)| send(ct, body)),
        Key::Archive(_) => place(&key(k)["at"]).and_then(|at| archive_view(&at, false)),
    }
}

fn archive_view(at: &Path, small: bool) -> Result<Response, Fail> {
    let name = at.file_name().unwrap_or_default().to_string_lossy();
    let mut no_answer = None;
    if matches!(Kind::of(&name), Kind::Photo | Kind::Video)
        && let Ok(Some(id)) = gallery().id_of(at)
    {
        let got = if small {
            immich::asset_small(&id)
        } else {
            immich::asset_preview(&id)
        };
        match got {
            Ok((ct, body)) => return Ok(send(ct, body)),
            Err(e) => no_answer = Some(e),
        }
    }
    // Not in the gallery (yet). A file that only the gallery can show (a
    // video) fails for the gallery's reason, not for its kind.
    show(Path::new(archive::FILES_MNT), at, small).map_err(|e| no_answer.unwrap_or(e))
}

/// The place of a file from its names: only in the person's own folders,
/// never the photo service's store.
pub fn place(names: &Value) -> Result<PathBuf, Fail> {
    let at = path_names(names)?;
    if at.len() < 2 || !layout::TOP_FOLDERS.contains(&at[0].as_str()) {
        return Err(no_view());
    }
    Ok(at.iter().collect())
}

/// The file `at` below `root`, when it is one the screen can show by itself.
/// `small`: only a small picture of it.
pub fn show(root: &Path, at: &Path, small: bool) -> Result<Response, Fail> {
    let name = at.file_name().unwrap_or_default().to_string_lossy();
    let ct = content_type(&name)
        .filter(|c| c.starts_with("image/") || c.starts_with("text/"))
        .ok_or_else(no_view)?;
    let unreadable = |e: std::io::Error| {
        eprintln!("alpd: files: not readable: {}", e.kind());
        Fail::new("media.unreadable", "This file could not be read.")
    };
    let f = import::open_file(root, at).map_err(unreadable)?;
    if small {
        return small_picture(f, ct);
    }
    let most = if ct.starts_with("text/") {
        TEXT_MAX
    } else if f.metadata().map_err(unreadable)?.len() <= PICTURE_MAX {
        PICTURE_MAX
    } else {
        return Err(Fail::new(
            "media.too_large",
            "This file is too large to show here.",
        ));
    };
    let mut body = Vec::new();
    f.take(most + 1)
        .read_to_end(&mut body)
        .map_err(unreadable)?;
    if body.len() as u64 > most {
        // A text is shown up to there. Half a picture is not: it grew
        // since its size was asked.
        if !ct.starts_with("text/") {
            return Err(Fail::new(
                "media.too_large",
                "This file is too large to show here.",
            ));
        }
        body.truncate(most as usize);
    }
    Ok(send(ct, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_phones_of_one_name_are_two() {
        let v = |n: &[&str]| n.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(phones_of(v(&["iPhone", "iPhone"]), v(&[])).len(), 2);
        assert_eq!(phones_of(v(&["Pixel 8", ""]), v(&["pixel 8", ""])).len(), 1);
        assert_eq!(phones_of(v(&[]), v(&["Pixel 8", "Pixel 8"])).len(), 1);
    }

    #[test]
    fn what_a_page_may_ask() {
        let a = ask(
            &json!({"path": ["Photos", "Pixel"], "search": "dog", "kind": "photo",
            "format": "JPG", "sort": "date", "offset": 200}),
        )
        .unwrap();
        assert_eq!(a.path, ["Photos", "Pixel"]);
        assert_eq!((a.kind, a.sort), (Some(Kind::Photo), Sort::Date));
        assert_eq!((a.format.as_deref(), a.offset), (Some("jpg"), 200));
        assert_eq!(ask(&json!({})).unwrap(), Ask::default());
        for bad in [
            json!({"path": ["..", "etc"]}),
            json!({"path": "Photos"}),
            json!({"kind": "all"}),
            json!({"sort": 1}),
            json!({"search": "x".repeat(2000)}),
        ] {
            assert!(ask(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn videos_are_played_in_ranges() {
        let data: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        let mut f = std::io::Cursor::new(data.clone());
        let r = ranged(&mut f, "video/mp4", 1000, Some("bytes=10-19")).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (206, &data[10..20]));
        assert!(
            r.headers
                .iter()
                .any(|(k, v)| *k == "Content-Range" && v == "bytes 10-19/1000")
        );
        let r = ranged(&mut f, "video/mp4", 1000, None).unwrap();
        assert_eq!((r.status, r.body.len()), (200, 1000));
        let r = ranged(&mut f, "video/mp4", 1000, Some("bytes=5000-")).unwrap();
        assert_eq!(r.status, 416);
        // A large video only in parts, each at most CHUNK.
        let big = CHUNK * 3;
        let r = ranged(
            &mut std::io::Cursor::new(Vec::new()),
            "video/mp4",
            big,
            None,
        )
        .unwrap();
        assert_eq!(r.status, 416);
        assert!(video_type("clip.MOV").is_ok());
        for bad in ["a.jpg", "a.txt", "a.mkv.exe", "noext"] {
            assert!(video_type(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_the_persons_folders_can_be_viewed() {
        let view = |q: &str| {
            let r = Request {
                method: "GET".into(),
                query: q.into(),
                ..Request::default()
            };
            view(&r).err().map(|f| f.key)
        };
        for q in [
            "",
            "at=%5B%22immich%22%2C%22upload%22%2C%22a.jpg%22%5D",
            "at=%5B%22Cameras%22%2C%22..%22%2C%22immich%22%2C%22a.jpg%22%5D",
            "at=%5B%22Cameras%22%5D",
            "at=%5B%22Cameras%22%2C%22a.svg%22%5D",
        ] {
            assert!(
                matches!(view(q), Some("media.type" | "media.path")),
                "{q}: {:?}",
                view(q)
            );
        }
    }

    #[test]
    fn a_choice_of_files_is_checked() {
        let ok = json!({"files": ["00000000000000ff"], "groups": [{"kind": "photo", "path": ["Photos"]}],
            "except": [["0000000000000001", 1]]});
        let p = picked(&ok, &filter).unwrap();
        assert!(p.files.contains(&255) && p.except[&1] == 1 && p.groups.len() == 1);
        assert!(picked(&json!({}), &filter).unwrap().is_empty());
        for bad in [
            json!([]),
            json!({"files": ["../../etc/passwd"]}),
            json!({"files": [255]}),
            json!({"files": vec!["00000000000000ff"; pick::MOST + 1]}),
            json!({"groups": [{"path": ["..", "x"]}]}),
            json!({"groups": vec![json!({}); pick::MOST_GROUPS + 1]}),
            json!({"except": [["00000000000000ff"]]}),
        ] {
            assert!(picked(&bad, &filter).is_err(), "{bad}");
        }
        assert!(wish(&json!({"folder": "1"})).is_err());
        assert_eq!(
            wish(&json!({"folder": 2, "format": "JPG", "search": " A  b "})).unwrap(),
            import::Wish {
                folder: Some(2),
                format: Some("jpg".into()),
                words: vec!["a".into(), "b".into()],
            }
        );
    }
}
