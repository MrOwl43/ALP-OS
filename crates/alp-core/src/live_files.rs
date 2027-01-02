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

use alp_live::fail::Fail;
use alp_live::filelist::{self, Ask, Filter, Key, Kind, Place};
use alp_live::gallerylist::{Asset, List};
use alp_live::marks::{Book, Mark};
use alp_live::pick::Picked;
use alp_live::whose::{self, Notes, Who};
use alp_live::{archive, bin_files, export, immich, import, index, layout, live, pairing};
use serde_json::{Value, json};

use crate::console::{Request, Response};
use crate::live_finder::{archive_picked, ask, text};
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

pub fn gallery() -> List {
    List::new(&index::path("alp"))
}

/// Which phone the photos came from, beside the list (ADR 0077).
pub fn notes() -> Notes {
    Notes::new(&index::path("alp"))
}

/// What the person said about files the photo service does not have.
pub fn book() -> Book {
    Book::new(&index::path("alp"))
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

/// The archive's lists as they are now.
pub fn archive() -> std::io::Result<filelist::Archive> {
    Ok(filelist::Archive {
        catalog: catalog(),
        gallery: gallery(),
        whose: notes().load(),
        marks: book().load()?,
        binned: bin_files::binned(&index::path("alp"))?,
    })
}

/// Every file of the archive.
pub fn each(say: &mut dyn FnMut(filelist::File)) -> std::io::Result<()> {
    archive()?.each(say)
}

/// The folders of the phones that are connected.
pub fn connected_phones(w: &whose::Whose) -> Vec<String> {
    (pairing::devices().iter())
        .filter(|d| !d.revoked)
        .map(|d| w.folder(&own_words(d)))
        .collect()
}

/// Bring the gallery's list up to date, beside. `again`: however new the
/// last look is. `false`: the photo service is not there to ask.
pub fn refresh(again: bool) -> bool {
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
        let res = alp_live::job::caught(|| read_gallery().and_then(|()| hand_over()))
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

/// How many photos the first reading of the gallery has so far.
pub fn reading_so_far() -> Option<u64> {
    reading().now.filter(|_| !gallery().complete())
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

/// What was said about photos the gallery did not have yet goes over to the
/// photo service now that it has them, so that both always say the same.
fn hand_over() -> Result<(), String> {
    let marks = book().load().map_err(|e| e.to_string())?;
    if marks.waiting().next().is_none() {
        return Ok(());
    }
    let list = gallery();
    let known = list.imported().map_err(|e| e.to_string())?;
    let (mut star, mut put_away, mut bin) = (Vec::new(), Vec::new(), Vec::new());
    for (at, said) in marks.waiting() {
        let Some(k) = known.of(at) else { continue };
        let one = (at.to_path_buf(), k.id);
        if said.favourite {
            star.push(one.clone());
        }
        if said.archived {
            put_away.push(one.clone());
        }
        if said.binned.is_some() {
            bin.push(one);
        }
    }
    let ids = |v: &[(PathBuf, u128)]| v.iter().map(|(_, n)| whose::text(*n)).collect::<Vec<_>>();
    let files = |v: &[(PathBuf, u128)]| v.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>();
    let numbers = |v: &[(PathBuf, u128)]| v.iter().map(|(_, n)| *n).collect();
    let said = |r: std::io::Result<()>| r.map_err(|e| e.to_string());
    if !star.is_empty() {
        immich::star(&ids(&star), true).map_err(|f| f.message)?;
        said(list.note(&numbers(&star), &|p| {
            p.favourite = true;
            true
        }))?;
        said(book().mark(Mark::Favourite, &files(&star), false))?;
    }
    if !put_away.is_empty() {
        immich::archive(&ids(&put_away), true).map_err(|f| f.message)?;
        said(list.note(&numbers(&put_away), &|p| {
            p.archived = true;
            true
        }))?;
        said(book().mark(Mark::Archive, &files(&put_away), false))?;
    }
    if !bin.is_empty() {
        immich::trash_assets(&ids(&bin)).map_err(|f| f.message)?;
        said(list.note(&numbers(&bin), &|_| false))?;
        said(book().restore(files(&bin).iter().map(PathBuf::as_path)))?;
    }
    Ok(())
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
            Some(p) => archive_picked(p).map(Self::Picked),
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
    let no_photo = |k: Option<Kind>| matches!(k, Some(Kind::Document | Kind::Other));
    let of_place = match a.place {
        Place::Kind(k) => Some(k),
        _ => None,
    };
    !no_photo(a.kind) && !no_photo(of_place)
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

/// What was chosen, as [`Notes`] knows it: all of it, or only the photos and
/// videos. An imported file keeps the place it has on the disk, as all others
/// do.
fn chosen(b: &Value, pictures: bool) -> Result<Vec<String>, Fail> {
    let mut ids = Vec::new();
    Wanted::read(b)?
        .each(&mut |f| match f.key {
            _ if pictures && !f.picture() => {}
            Key::Gallery(id) => ids.push(id),
            Key::Archive(at) => ids.push(whose::id_of(&at)),
        })
        .map_err(filelist::unread)?;
    if ids.is_empty() {
        return Err(Fail::new("files.none", "Nothing is selected."));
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
    let ids = chosen(b, true)?;
    noted(notes().put(&ids, &device, &folder), ids.len())
}

/// `POST files/tag {picked, tag}`.
pub fn tag(b: &Value) -> Result<Response, Fail> {
    let tag = named(b, "tag")?;
    let ids = chosen(b, false)?;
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
}
