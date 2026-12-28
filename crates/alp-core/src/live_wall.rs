// SPDX-License-Identifier: AGPL-3.0-or-later
//! The person's own photo behind Home and the lock screen, or the photos of a folder one after
//! the other (demo 0.28, Display: `wall24`).
//!
//! Nothing is copied: only *which* photo or folder is kept, inside the
//! archive's index, so it is locked with everything else. A folder can hold
//! hundreds of thousands of photos; [`MOST`] of them take part, spread over
//! the whole folder.

use std::collections::BinaryHeap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::filelist::{self, Ask, File, Key, Kind};
use alp_live::homephotos::{self, Choice, Kept};
use alp_live::secret_move;
use serde_json::{Value, json};

use crate::console::{Request, Response};
use crate::live_files;
use crate::live_media::{dest_ok, path_names, query_param};

/// Photos of a folder that take part.
const MOST: usize = 500;
/// A folder's photos are looked up again after this long.
const AGAIN: Duration = Duration::from_secs(3600);

/// A choice as the screen names it: a key of `files/list`, or a folder.
fn read(b: &Value) -> Option<Choice> {
    let v = &b["photo"];
    if let Some(id) = v["gallery"].as_str() {
        let plain = id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        return (plain && !id.is_empty()).then(|| Choice::Gallery(id.into()));
    }
    if v.is_object() {
        return live_files::place(&v["at"]).ok().map(Choice::At);
    }
    let names = path_names(&b["folder"]).ok()?;
    (!names.is_empty()).then_some(Choice::Folder(names))
}

/// `state.home_photos`, only with the archive's index open. The lock
/// screen shows the photo too (ADR 0078).
pub fn state() -> Value {
    shown(homephotos::here().kept(), secret_move::working())
}

/// `moving`: files go into the Secret folder now. Until that is done a
/// folder's photos wait: one of them may be on its way there.
fn shown(k: Option<Kept>, moving: bool) -> Value {
    match k {
        Some(k) if matches!(k.choice, Choice::Folder(_)) => match moving {
            true => Value::Null,
            false => json!({"kind": "folder", "photos": k.photos, "change": k.change}),
        },
        Some(k) => json!({"kind": "photo", "photos": k.photos, "change": k.change}),
        None => Value::Null,
    }
}

/// Up to `most` photos of a folder in an order that looks random but stays
/// the same, whatever the folder's size.
fn some_of(folder: &[String], most: usize, each: filelist::Each) -> Result<Vec<Key>, Fail> {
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
    })
    .map_err(filelist::unread)?;
    Ok(best.into_sorted_vec().into_iter().map(|(_, k)| k).collect())
}

/// The photos of the folder shown now, as they were looked up.
struct Listed {
    folder: Vec<String>,
    /// [`Kept::change`]: it starts again at 1 after a colour, so the folder
    /// is compared too.
    change: u64,
    at: Instant,
    keys: Vec<Key>,
}

type Seen = Option<Listed>;
static SEEN: Mutex<Seen> = Mutex::new(None);

fn seen() -> std::sync::MutexGuard<'static, Seen> {
    SEEN.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One look through a folder at a time.
static LOOKING: Mutex<()> = Mutex::new(());

/// Looks the folder up; kept only when it was read to its end and is still
/// the one chosen.
fn look(folder: &[String], change: u64) -> Result<Vec<Key>, Fail> {
    let keys = some_of(folder, MOST, &mut |say| live_files::each(say))?;
    let still = homephotos::here().kept().is_some_and(|k| {
        k.change == change && matches!(&k.choice, Choice::Folder(f) if f == folder)
    });
    if still {
        *seen() = Some(Listed {
            folder: folder.to_vec(),
            change,
            at: Instant::now(),
            keys: keys.clone(),
        });
    }
    Ok(keys)
}

/// The `n`th photo of what is known of the folder, and is that old?
fn known(folder: &[String], change: u64, n: usize) -> Option<(Option<Key>, bool)> {
    seen()
        .as_ref()
        .filter(|s| s.change == change && s.folder == folder)
        .map(|s| (nth(&s.keys, n), s.at.elapsed() >= AGAIN))
}

fn nth(keys: &[Key], n: usize) -> Option<Key> {
    keys.get(n % keys.len().max(1)).cloned()
}

fn of_folder(folder: Vec<String>, change: u64, n: usize) -> Result<Option<Key>, Fail> {
    let known_now = |folder: &[String]| known(folder, change, n);
    if let Some((key, old)) = known_now(&folder) {
        if old {
            // The next photo does not wait for a long look.
            std::thread::spawn(move || {
                if let Ok(_one) = LOOKING.try_lock() {
                    // Not read: the photos known so far stay.
                    let _ = look(&folder, change);
                }
            });
        }
        return Ok(key);
    }
    let _one = LOOKING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Somebody else may have looked while this waited.
    match known_now(&folder) {
        Some((key, _)) => Ok(key),
        None => Ok(nth(&look(&folder, change)?, n)),
    }
}

fn none_there() -> Fail {
    Fail::new("home.no_photos", "There are no photos in this folder.")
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
        homephotos::here().clear().map_err(failed)?;
        return Ok(Response::json(200, &json!({"home_photos": null})));
    }
    let c = read(b).ok_or_else(wrong)?;
    let photo = match &c {
        Choice::Folder(_) => None,
        Choice::At(at) => Some(Key::Archive(at.clone())),
        Choice::Gallery(id) => Some(Key::Gallery(id.clone())),
    };
    let keys = match &c {
        Choice::Folder(f) => some_of(f, MOST, &mut |say| live_files::each(say))?,
        _ => Vec::new(),
    };
    // From here on no move into the Secret folder deletes an original
    // before it has looked at the choice made here.
    let here = homephotos::here();
    if secret_move::working() {
        return Err(Fail::new(
            "secret.move_busy",
            "Files are being moved now. Try again when that is done.",
        ));
    }
    let folder = match &c {
        Choice::Folder(f) => f.clone(),
        _ => Vec::new(),
    };
    let photos = match photo {
        Some(k) => {
            // One that cannot be shown is told now, not as an empty Home.
            let r = live_files::picture(&k)?;
            if !r.content_type.starts_with("image/") {
                return Err(wrong());
            }
            1
        }
        None if keys.is_empty() => return Err(none_there()),
        None => keys.len() as u64,
    };
    let k = here.set(c, photos).map_err(failed)?;
    drop(here);
    *seen() = Some(Listed {
        folder,
        change: k.change,
        at: Instant::now(),
        keys,
    });
    Ok(Response::json(
        200,
        &json!({"home_photos": shown(Some(k), false)}),
    ))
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
    let n = query_param(&req.query, "n")
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    let k = homephotos::here().kept().ok_or_else(none_there)?;
    let key = match k.choice {
        Choice::At(at) => Key::Archive(at),
        Choice::Gallery(id) => Key::Gallery(id),
        Choice::Folder(_) if secret_move::working() => return Err(none_there()),
        Choice::Folder(f) => of_folder(f, k.change, n)?.ok_or_else(none_there)?,
    };
    live_files::picture(&key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_photo_or_a_folder_of_the_archive() {
        let ok = |v: Value| read(&v).unwrap();
        assert_eq!(
            ok(json!({"photo": {"gallery": "0b1c-22"}})),
            Choice::Gallery("0b1c-22".into())
        );
        assert_eq!(
            ok(json!({"photo": {"at": ["Cameras", "a.jpg"]}})),
            Choice::At("Cameras/a.jpg".into())
        );
        assert_eq!(
            ok(json!({"folder": ["Photos", "Pixel 8"]})),
            Choice::Folder(vec!["Photos".into(), "Pixel 8".into()])
        );
        for bad in [
            json!({"photo": {"gallery": "../x"}}),
            json!({"photo": {"gallery": ""}}),
            json!({"photo": {"at": ["..", "etc", "passwd"]}}),
            json!({"photo": {"at": ["Cameras"]}}),
            // The Secret folder and the photo service's store.
            json!({"photo": {"at": [".alp-secret", "data", "a.jpg"]}}),
            json!({"photo": {"at": ["run", "alp", "secret", "a.jpg"]}}),
            json!({"photo": {"at": ["immich", "upload", "a.jpg"]}}),
            json!({"photo": "/etc/passwd"}),
            json!({"folder": []}),
            json!({"folder": ["Photos", ".."]}),
            json!({"folder": "Photos"}),
            json!([]),
        ] {
            assert!(read(&bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_folder_waits_while_files_become_secret() {
        let kept = |choice| Kept {
            choice,
            photos: 3,
            change: 7,
        };
        let folder = Some(kept(Choice::Folder(vec!["Photos".into()])));
        assert_eq!(shown(folder.clone(), true), Value::Null);
        assert_eq!(shown(folder, false)["kind"], "folder");
        // A photo that is on its way there is no choice any more by then.
        let photo = Some(kept(Choice::Gallery("a".into())));
        assert_eq!(shown(photo, true)["kind"], "photo");
        assert_eq!(shown(None, false), Value::Null);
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
            from: String::new(),
            tags: Vec::new(),
            store: None,
            live: None,
        };
        let mut all = |say: &mut dyn FnMut(File)| {
            for n in 0..20_000 {
                say(file(n, if n % 2 == 0 { Kind::Photo } else { Kind::Video }));
            }
            Ok(())
        };
        let a = some_of(&["Photos".into()], 50, &mut all).unwrap();
        assert_eq!(a.len(), 50);
        assert_eq!(a, some_of(&["Photos".into()], 50, &mut all).unwrap());
        let n = |k: &Key| match k {
            Key::Gallery(id) => id[3..].parse::<u32>().unwrap(),
            Key::Archive(_) => 0,
        };
        assert!(a.iter().all(|k| n(k) % 2 == 0), "photos only");
        assert!(a.iter().any(|k| n(k) < 5000) && a.iter().any(|k| n(k) > 15_000));
        assert!(
            some_of(&["Documents".into()], 50, &mut all)
                .unwrap()
                .is_empty()
        );
    }
}
