// SPDX-License-Identifier: AGPL-3.0-or-later
//! The person's own photo behind Home, or the photos of a folder one after
//! the other (demo 0.28, Display: `wall24`).
//!
//! Nothing is copied: only *which* photo or folder is kept, inside the
//! archive's index, so it is locked with everything else. A folder can hold
//! hundreds of thousands of photos; [`MOST`] of them take part, spread over
//! the whole folder.

use std::collections::BinaryHeap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::filelist::{self, Ask, File, Key, Kind};
use alp_live::index;
use serde_json::{Value, json};

use crate::console::{Request, Response};
use crate::live_files;
use crate::live_media::{dest_ok, path_names, query_param};

/// Photos of a folder that take part.
const MOST: usize = 500;
/// A folder's photos are looked up again after this long.
const AGAIN: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Wall {
    Photo(Key),
    Folder(Vec<String>),
}

fn at() -> PathBuf {
    index::path("alp/home-photos.json")
}

/// A photo as the screen names it: the key of `files/list`.
fn key_of(v: &Value) -> Option<Key> {
    if let Some(id) = v["gallery"].as_str() {
        let plain = id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        return (plain && !id.is_empty()).then(|| Key::Gallery(id.into()));
    }
    let names = path_names(&v["at"]).ok()?;
    (names.len() >= 2).then(|| Key::Archive(names.iter().collect()))
}

impl Wall {
    fn read(v: &Value) -> Option<Self> {
        if v["photo"].is_object() {
            return key_of(&v["photo"]).map(Wall::Photo);
        }
        let names = path_names(&v["folder"]).ok()?;
        (!names.is_empty()).then_some(Wall::Folder(names))
    }

    fn json(&self) -> Value {
        match self {
            Wall::Photo(k) => json!({"photo": live_files::key(k)}),
            Wall::Folder(f) => json!({"folder": f}),
        }
    }
}

/// What is kept: the choice, how many photos take part, and a number that
/// changes with every choice.
fn kept() -> Option<(Wall, u64, u64)> {
    let text = fs::read_to_string(at()).ok().filter(|t| t.len() <= 16384)?;
    let v: Value = serde_json::from_str(&text).ok()?;
    Some((
        Wall::read(&v)?,
        v["photos"].as_u64()?,
        v["change"].as_u64()?,
    ))
}

/// `state.home_photos`, only with the archive's index open and for a
/// signed-in console.
pub fn state() -> Value {
    match kept() {
        Some((w, photos, change)) => json!({
            "kind": match w { Wall::Photo(_) => "photo", Wall::Folder(_) => "folder" },
            "photos": photos, "change": change,
        }),
        None => Value::Null,
    }
}

/// Up to `most` photos of a folder in an order that looks random but stays
/// the same, whatever the folder's size.
fn some_of(folder: &[String], most: usize, each: filelist::Each) -> Vec<Key> {
    let ask = Ask {
        path: folder.to_vec(),
        kind: Some(Kind::Photo),
        ..Ask::default()
    };
    let mut best: BinaryHeap<(u64, Key)> = BinaryHeap::new();
    filelist::found(&ask, each, &mut |f: File| {
        best.push((f.id(), f.key));
        if best.len() > most {
            best.pop();
        }
    });
    best.into_sorted_vec().into_iter().map(|(_, k)| k).collect()
}

type Seen = Option<(u64, Instant, Vec<Key>)>;
static SEEN: Mutex<Seen> = Mutex::new(None);

fn seen() -> std::sync::MutexGuard<'static, Seen> {
    SEEN.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `POST home/background {photo: key}`, `{folder: [names]}` or `{}` (a
/// colour again).
pub fn set(b: &Value) -> Result<Response, Fail> {
    let wrong = || Fail::new("request.json", "This is not a photo or a folder.");
    let failed = |e: std::io::Error| {
        eprintln!("alpd: home background: not saved: {}", e.kind());
        Fail::new("internal", "The setting was not saved. Please try again.")
    };
    if b.as_object().is_some_and(serde_json::Map::is_empty) {
        *seen() = None;
        return match fs::remove_file(at()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed(e)),
            _ => Ok(Response::json(200, &json!({"home_photos": null}))),
        };
    }
    let w = Wall::read(b).ok_or_else(wrong)?;
    let change = kept().map_or(1, |k| k.2.wrapping_add(1) & 0xffff_ffff);
    let photos = match &w {
        Wall::Photo(k) => {
            // One that cannot be shown is told now, not as an empty Home.
            let r = live_files::picture(k)?;
            if !r.content_type.starts_with("image/") {
                return Err(wrong());
            }
            1
        }
        Wall::Folder(f) => {
            let keys = some_of(f, MOST, &mut |say| live_files::each(say));
            if keys.is_empty() {
                return Err(Fail::new(
                    "home.no_photos",
                    "There are no photos in this folder.",
                ));
            }
            let n = keys.len() as u64;
            *seen() = Some((change, Instant::now(), keys));
            n
        }
    };
    let mut v = w.json();
    v["photos"] = photos.into();
    v["change"] = change.into();
    let tmp = at().with_extension("json.tmp");
    let write = || -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(v.to_string().as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, at())
    };
    write().map_err(failed)?;
    Ok(Response::json(200, &json!({"home_photos": state()})))
}

/// `GET home/background/photo?n=<number>`: the photo, or the `n`th of the
/// folder (it starts again at the end).
pub fn photo(req: &Request) -> Result<Response, Fail> {
    if !dest_ok(req) {
        return Err(Fail::new(
            "request.forbidden",
            "This request is only allowed from the ALPArchive screen.",
        ));
    }
    let gone = || Fail::new("home.no_photos", "There are no photos in this folder.");
    let n = query_param(&req.query, "n")
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    let (w, _, change) = kept().ok_or_else(gone)?;
    let key = match w {
        Wall::Photo(k) => k,
        Wall::Folder(f) => {
            let there = seen()
                .as_ref()
                .filter(|s| s.0 == change && s.1.elapsed() < AGAIN)
                .map(|s| s.2.get(n % s.2.len().max(1)).cloned());
            match there {
                Some(k) => k,
                None => {
                    let keys = some_of(&f, MOST, &mut |say| live_files::each(say));
                    let k = keys.get(n % keys.len().max(1)).cloned();
                    *seen() = Some((change, Instant::now(), keys));
                    k
                }
            }
            .ok_or_else(gone)?
        }
    };
    live_files::picture(&key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_photo_or_a_folder_of_the_archive() {
        let ok = json!({"photo": {"gallery": "0b1c-22"}});
        assert_eq!(Wall::read(&ok).unwrap().json(), ok);
        let ok = json!({"photo": {"at": ["Photos", "a.jpg"]}});
        assert_eq!(Wall::read(&ok).unwrap().json(), ok);
        let ok = json!({"folder": ["Photos", "Pixel 8"]});
        assert_eq!(Wall::read(&ok).unwrap().json(), ok);
        for bad in [
            json!({"photo": {"gallery": "../x"}}),
            json!({"photo": {"gallery": ""}}),
            json!({"photo": {"at": ["..", "etc", "passwd"]}}),
            json!({"photo": {"at": ["one"]}}),
            json!({"photo": "/etc/passwd"}),
            json!({"folder": []}),
            json!({"folder": ["Photos", ".."]}),
            json!({"folder": "Photos"}),
            json!([]),
        ] {
            assert!(Wall::read(&bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_large_folder_gives_a_few_from_everywhere() {
        let file = |n: u32, kind: Kind| File {
            key: Key::Gallery(format!("id-{n}")),
            name: format!("{n}.jpg"),
            kind,
            size: 1,
            day: None,
            device: "Pixel".into(),
            store: None,
            live: None,
        };
        let mut all = |say: &mut dyn FnMut(File)| {
            for n in 0..20_000 {
                say(file(n, if n % 2 == 0 { Kind::Photo } else { Kind::Video }));
            }
        };
        let a = some_of(&["Photos".into()], 50, &mut all);
        assert_eq!(a.len(), 50);
        assert_eq!(a, some_of(&["Photos".into()], 50, &mut all));
        let n = |k: &Key| match k {
            Key::Gallery(id) => id[3..].parse::<u32>().unwrap(),
            Key::Archive(_) => 0,
        };
        assert!(a.iter().all(|k| n(k) % 2 == 0), "photos only");
        assert!(a.iter().any(|k| n(k) < 5000) && a.iter().any(|k| n(k) > 15_000));
        assert!(some_of(&["Documents".into()], 50, &mut all).is_empty());
    }
}
