// SPDX-License-Identifier: AGPL-3.0-or-later
//! The person's own photo behind Home and the lock screen, or some of their
//! photos one after the other (demo 0.70, Display: `wall24`).
//!
//! Nothing is copied: only *which* photos and folders is kept, inside the
//! archive's index, so it is locked with everything else. A choice can be
//! hundreds of thousands of photos; [`MOST`] of them take part, spread over
//! all of it.

use std::collections::BinaryHeap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::filelist::{self, File, Filter, Key, Kind};
use alp_live::homephotos::{self, Choice, Kept};
use alp_live::pick::Picked;
use alp_live::secret_move;
use serde_json::{Value, json};

use crate::console::{Request, Response};
use crate::live_files;
use crate::live_finder::archive_picked;
use crate::live_media::{dest_ok, query_param};

/// Photos of a larger choice that take part.
const MOST: usize = 500;
/// They are looked up again after this long.
const AGAIN: Duration = Duration::from_secs(3600);

/// A choice as the screen names it: a key of `files/list`, or steps as for
/// `files/chosen`.
fn read(b: &Value) -> Option<Choice> {
    let v = &b["photo"];
    if let Some(id) = v["gallery"].as_str() {
        let plain = id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        return (plain && !id.is_empty()).then(|| Choice::Gallery(id.into()));
    }
    if v.is_object() {
        return live_files::place(&v["at"]).ok().map(Choice::At);
    }
    let steps = &b["picked"];
    let some = archive_picked(steps).is_ok_and(|p| !p.is_empty());
    (some && steps.to_string().len() as u64 <= homephotos::LONGEST / 2)
        .then(|| Choice::Picked(steps.clone()))
}

/// `state.home_photos`, only with the archive's index open. The lock
/// screen shows the photo too (ADR 0078).
pub fn state() -> Value {
    shown(homephotos::here().kept(), secret_move::working())
}

/// `moving`: files go into the Secret folder now. Until that is done the
/// photos of a larger choice wait: one of them may be on its way there.
fn shown(k: Option<Kept>, moving: bool) -> Value {
    match k {
        Some(k) if matches!(k.choice, Choice::Picked(_)) => match moving {
            true => Value::Null,
            false => json!({"kind": "photos", "photos": k.photos, "change": k.change}),
        },
        Some(k) => json!({"kind": "photo", "photos": k.photos, "change": k.change}),
        None => Value::Null,
    }
}

/// Up to `most` photos of a choice in an order that looks random but stays
/// the same, however many it is.
fn some_of(p: &Picked<Filter>, most: usize, each: filelist::Each) -> Result<Vec<Key>, Fail> {
    let mut best: BinaryHeap<(u64, Key)> = BinaryHeap::new();
    each(&mut |f: File| {
        if f.kind == Kind::Photo && p.has(f.id(), |g| g.finds(&f)) {
            best.push((f.id(), f.key));
            if best.len() > most {
                best.pop();
            }
        }
    })
    .map_err(filelist::unread)?;
    Ok(best.into_sorted_vec().into_iter().map(|(_, k)| k).collect())
}

/// The photos of the choice shown now, as they were looked up.
struct Listed {
    steps: Value,
    /// [`Kept::change`]: it starts again at 1 after a colour, so the steps
    /// are compared too.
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

/// One look through the archive at a time.
static LOOKING: Mutex<()> = Mutex::new(());

/// Looks the photos up; kept only when the list was read to its end and they
/// are still the ones chosen.
fn look(steps: &Value, change: u64) -> Result<Vec<Key>, Fail> {
    let keys = some_of(&archive_picked(steps)?, MOST, &mut |say| {
        live_files::each(say)
    })?;
    let still = homephotos::here().kept().is_some_and(|k| {
        k.change == change && matches!(&k.choice, Choice::Picked(s) if s == steps)
    });
    if still {
        *seen() = Some(Listed {
            steps: steps.clone(),
            change,
            at: Instant::now(),
            keys: keys.clone(),
        });
    }
    Ok(keys)
}

/// The `n`th photo of what is known of the choice, and is that old?
fn known(steps: &Value, change: u64, n: usize) -> Option<(Option<Key>, bool)> {
    seen()
        .as_ref()
        .filter(|s| s.change == change && s.steps == *steps)
        .map(|s| (nth(&s.keys, n), s.at.elapsed() >= AGAIN))
}

fn nth(keys: &[Key], n: usize) -> Option<Key> {
    keys.get(n % keys.len().max(1)).cloned()
}

fn of_picked(steps: Value, change: u64, n: usize) -> Result<Option<Key>, Fail> {
    if let Some((key, old)) = known(&steps, change, n) {
        if old {
            // The next photo does not wait for a long look.
            std::thread::spawn(move || {
                if let Ok(_one) = LOOKING.try_lock() {
                    // Not read: the photos known so far stay.
                    let _ = look(&steps, change);
                }
            });
        }
        return Ok(key);
    }
    let _one = LOOKING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Somebody else may have looked while this waited.
    match known(&steps, change, n) {
        Some((key, _)) => Ok(key),
        None => Ok(nth(&look(&steps, change)?, n)),
    }
}

fn none_there() -> Fail {
    Fail::new("home.no_photos", "There are no photos in what you chose.")
}

/// `GET home/background`: the larger choice again, as steps, to change it.
pub fn chosen() -> Result<Response, Fail> {
    let steps = match homephotos::here().kept().map(|k| k.choice) {
        Some(Choice::Picked(s)) => s,
        _ => json!([]),
    };
    Ok(Response::json(200, &json!({ "picked": steps })))
}

/// `POST home/background {photo: key}`, `{picked: steps}` (as
/// `files/chosen`) or `{}` (a colour again).
pub fn set(b: &Value) -> Result<Response, Fail> {
    let wrong = || Fail::new("request.json", "This is not a choice of photos.");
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
        Choice::Picked(_) => None,
        Choice::At(at) => Some(Key::Archive(at.clone())),
        Choice::Gallery(id) => Some(Key::Gallery(id.clone())),
    };
    let keys = match &c {
        Choice::Picked(s) => some_of(&archive_picked(s)?, MOST, &mut |say| live_files::each(say))?,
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
    let steps = match &c {
        Choice::Picked(s) => s.clone(),
        _ => Value::Null,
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
        steps,
        change: k.change,
        at: Instant::now(),
        keys,
    });
    Ok(Response::json(
        200,
        &json!({"home_photos": shown(Some(k), false)}),
    ))
}

/// `GET home/background/photo?n=<number>`: the photo, or the `n`th of them
/// (it starts again at the end).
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
        Choice::Picked(_) if secret_move::working() => return Err(none_there()),
        Choice::Picked(s) => of_picked(s, k.change, n)?.ok_or_else(none_there)?,
    };
    live_files::picture(&key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_photos_of_the_archive() {
        let ok = |v: Value| read(&v).unwrap();
        assert_eq!(
            ok(json!({"photo": {"gallery": "0b1c-22"}})),
            Choice::Gallery("0b1c-22".into())
        );
        assert_eq!(
            ok(json!({"photo": {"at": ["Cameras", "a.jpg"]}})),
            Choice::At("Cameras/a.jpg".into())
        );
        let steps = json!([["+", {"path": ["Pixel 8"]}], ["-", "00000000000000ff"]]);
        assert_eq!(ok(json!({ "picked": steps })), Choice::Picked(steps));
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
            json!({"picked": []}),
            json!({"picked": [["+", {"path": ["Photos", ".."]}]]}),
            json!({"picked": "Photos"}),
            json!([]),
        ] {
            assert!(read(&bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn many_photos_wait_while_files_become_secret() {
        let kept = |choice| Kept {
            choice,
            photos: 3,
            change: 7,
        };
        let many = Some(kept(Choice::Picked(json!([["+", {}]]))));
        assert_eq!(shown(many.clone(), true), Value::Null);
        assert_eq!(shown(many, false)["kind"], "photos");
        // A photo that is on its way there is no choice any more by then.
        let photo = Some(kept(Choice::Gallery("a".into())));
        assert_eq!(shown(photo, true)["kind"], "photo");
        assert_eq!(shown(None, false), Value::Null);
    }

    #[test]
    fn a_large_choice_gives_a_few_from_everywhere() {
        let file = |n: u32, kind: Kind| File {
            kind,
            device: "Pixel".into(),
            ..File::new(Key::Gallery(format!("id-{n}")), format!("{n}.jpg"), 1, None)
        };
        let mut all = |say: &mut dyn FnMut(File)| {
            for n in 0..20_000 {
                say(file(n, if n % 2 == 0 { Kind::Photo } else { Kind::Video }));
            }
            Ok(())
        };
        let of = |v: Value| archive_picked(&v).unwrap();
        let pixel = of(json!([["+", {"path": ["Pixel"]}]]));
        let a = some_of(&pixel, 50, &mut all).unwrap();
        assert_eq!(a.len(), 50);
        assert_eq!(a, some_of(&pixel, 50, &mut all).unwrap());
        let n = |k: &Key| match k {
            Key::Gallery(id) => id[3..].parse::<u32>().unwrap(),
            Key::Archive(_) => 0,
        };
        assert!(a.iter().all(|k| n(k) % 2 == 0), "photos only");
        assert!(a.iter().any(|k| n(k) < 5000) && a.iter().any(|k| n(k) > 15_000));
        assert!(
            some_of(&of(json!([["+", {"path": ["Documents"]}]])), 50, &mut all)
                .unwrap()
                .is_empty()
        );
    }
}
