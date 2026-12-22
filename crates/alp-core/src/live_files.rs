// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Files page's side in alpd (feature `archive_files`): the archive's
//! own files as `alp_live::filelist` arranges them, and a picture or the
//! text of one of them. Read only, for the signed-in console.
//!
//! The gallery's photos come from a list of our own that is kept up to date
//! when the page is used (`gallerylist`): the page shows what the list has
//! and never waits for the photo service.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::filelist::{self, Ask, Key, Kind, Sort};
use alp_live::gallerylist::List;
use alp_live::{archive, export, immich, import, index, layout, live};
use serde_json::{Value, json};

use crate::console::{Request, Response};
use crate::live_media::{TEXT_MAX, content_type, dest_ok, file_headers, path_names, query_param};

/// The gallery is asked for changes at most this often.
const FRESH: Duration = Duration::from_secs(30);
/// Read whole again at most this often when the numbers do not agree.
const AGAIN: Duration = Duration::from_secs(3600);
/// Changes from a little before the last look come again, so none is lost.
const OVERLAP: u64 = 300;
/// A picture straight from the archive is read up to this size.
const PICTURE_MAX: u64 = 32 << 20;

#[derive(Default)]
struct Reading {
    /// The gallery is being read; so many photos so far on the first time.
    now: Option<u64>,
    looked: Option<Instant>,
    whole: Option<Instant>,
    /// Our number and the gallery's differed at the last look too.
    differs: bool,
}

static READING: Mutex<Reading> = Mutex::new(Reading {
    now: None,
    looked: None,
    whole: None,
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

pub fn catalog() -> PathBuf {
    index::path("alp/files.catalog")
}

/// Every file of the archive.
pub fn each(say: &mut dyn FnMut(filelist::File)) {
    filelist::each(&catalog(), &gallery(), say);
}

/// Bring the gallery's list up to date, beside.
fn refresh() {
    {
        let mut r = reading();
        if r.now.is_some() || r.looked.is_some_and(|t| t.elapsed() < FRESH) || !immich::ping() {
            return;
        }
        r.now = Some(0);
    }
    std::thread::spawn(|| {
        let res = read_gallery();
        let mut r = reading();
        r.now = None;
        r.looked = Some(Instant::now());
        if let Err(e) = res {
            eprintln!("alpd: files: the gallery's list was not read: {e}");
        }
    });
}

fn read_gallery() -> Result<(), String> {
    let l = gallery();
    let now = live::rfc3339_ago(OVERLAP);
    let mut ask = |q: Value| immich::search_assets(&q);
    let mut changes = l.read_changes(&now, &mut ask)?;
    if changes {
        // Deleted for good, or moved to the gallery's locked folder: those
        // are in no list of changes, only the numbers tell.
        let differs = immich::asset_count().is_some_and(|n| n != l.count());
        let mut r = reading();
        if differs && r.differs && r.whole.is_none_or(|t| t.elapsed() > AGAIN) {
            changes = false;
        }
        r.differs = differs;
    }
    if changes {
        return Ok(());
    }
    reading().whole = Some(Instant::now());
    l.read_all(&now, &mut ask, &mut |n| {
        reading().now = Some(n);
        index::is_open() && archive::is_open()
    })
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
    })
}

fn key(k: &Key) -> Value {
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
    refresh();
    let mut v = page(&a, Path::new(archive::FILES_MNT), &mut |say| each(say));
    let now = reading().now;
    // The first reading of a gallery: the list is still growing.
    v["reading"] = json!(now.filter(|_| !gallery().complete()));
    Ok(Response::json(200, &v))
}

/// One page of the files `each` gives; those with a place are below `root`.
pub fn page(a: &Ask, root: &Path, each: filelist::Each) -> Value {
    let p = filelist::page(a, each);
    let files: Vec<Value> = p
        .files
        .iter()
        // The person may have deleted it since.
        .filter(|f| match &f.key {
            Key::Archive(at) => std::fs::symlink_metadata(root.join(at)).is_ok(),
            Key::Gallery(_) => true,
        })
        .map(|f| {
            json!({"name": f.name, "kind": f.kind.word(), "size_bytes": f.size,
                "day": f.day.map(layout::Day::day_folder), "device": f.device,
                "key": key(&f.key)})
        })
        .collect();
    json!({
        "folders": p.folders.iter().map(|(n, c)| json!({"name": n, "files": c})).collect::<Vec<_>>(),
        "files": files, "all": p.all, "bytes": p.bytes, "more": p.more,
        "offset": a.offset, "next": a.offset + p.files.len(),
        "formats": p.formats, "devices": p.devices,
    })
}

/// How many files these find, and how much that is.
pub fn sum(a: &Ask, each: filelist::Each) -> (u64, u64) {
    let (mut n, mut bytes) = (0u64, 0u64);
    filelist::found(a, each, &mut |f| {
        // A live photo is two files.
        n += 1 + u64::from(f.live.is_some());
        bytes += f.size;
    });
    (n, bytes)
}

/// `POST files/export/find {path, search, kind, device}`: what an export
/// would copy.
pub fn export_find(b: &Value) -> Result<Response, Fail> {
    let a = ask(b)?;
    refresh();
    let (files, bytes) = sum(&a, &mut |say| each(say));
    let mut devices = std::collections::BTreeSet::new();
    each(&mut |f| {
        if devices.len() < 200 && !devices.contains(&f.device) {
            devices.insert(f.device);
        }
    });
    Ok(Response::json(
        200,
        &json!({"files": files, "bytes": bytes, "devices": devices}),
    ))
}

/// `POST files/export/start {media, path, search, kind, device}`: copy every file
/// these find to the disk `media`.
pub fn export_start(b: &Value) -> Result<Response, Fail> {
    let media = text(b, "media")?
        .ok_or_else(|| Fail::new("request.json", "\"media\" is missing."))?
        .to_string();
    let a = ask(b)?;
    export::start(
        &media,
        sum(&a, &mut |say| each(say)),
        Box::new(move |copy| {
            let mut go_on = true;
            filelist::found(&a, &mut |say| each(say), &mut |f| {
                go_on = go_on && copy(f);
            });
        }),
        None,
    )?;
    Ok(Response::json(202, &json!({})))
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
    if let Some(id) = query_param(&req.query, "gallery") {
        let (ct, body) = immich::asset_preview(&id)?;
        return Ok(send(ct, body));
    }
    let at = query_param(&req.query, "at")
        .and_then(|p| serde_json::from_str::<Value>(&p).ok())
        .ok_or_else(no_view)
        .and_then(|v| place(&v))?;
    let name = at.file_name().unwrap_or_default().to_string_lossy();
    if matches!(Kind::of(&name), Kind::Photo | Kind::Video)
        && let Some(id) = gallery().id_of(&at)
        && let Ok((ct, body)) = immich::asset_preview(&id)
    {
        return Ok(send(ct, body));
    }
    // Not in the gallery (yet).
    show(Path::new(archive::FILES_MNT), &at)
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
pub fn show(root: &Path, at: &Path) -> Result<Response, Fail> {
    let name = at.file_name().unwrap_or_default().to_string_lossy();
    let ct = content_type(&name)
        .filter(|c| c.starts_with("image/") || c.starts_with("text/"))
        .ok_or_else(no_view)?;
    let unreadable = |e: std::io::Error| {
        eprintln!("alpd: files: not readable: {}", e.kind());
        Fail::new("media.unreadable", "This file could not be read.")
    };
    let f = import::open_file(root, at).map_err(unreadable)?;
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
    f.take(most).read_to_end(&mut body).map_err(unreadable)?;
    Ok(send(ct, body))
}

#[cfg(test)]
mod tests {
    use super::*;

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
