// SPDX-License-Identifier: AGPL-3.0-or-later
//! The open Secret folder in alpd (ADR 0037): its files as the Files page
//! shows the archive's, and what goes into and out of it. Who may ask is
//! decided in `live_api`; every function here gets the way in
//! ([`Hold`]) that `alp_live::secret::enter` gave.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use alp_live::fail::Fail;
use alp_live::filefound::{Rows, SECRET};
use alp_live::filelist::{self, File, Filter, Key, Kind};
use alp_live::gallerylist::Stamp;
use alp_live::import::Catalog;
use alp_live::pick::Picked;
use alp_live::secret::{self, Hold};
use alp_live::{export, secret_move};
use serde_json::{Value, json};

use crate::console::{Request, Response};
use crate::live_files::{self, place, show};
use crate::live_finder::{self, ask, picked};
use crate::live_media::{dest_ok, query_param};

fn each(say: &mut dyn FnMut(File)) -> std::io::Result<()> {
    filelist::cataloged(&secret::catalog(), say)
}

/// The open folder's own list. alpd keeps no tags or favourites of it: they
/// would tell what is in it.
struct Inside;

impl Rows for Inside {
    fn each(&self, say: &mut dyn FnMut(u64, File)) -> std::io::Result<()> {
        filelist::cataloged_at(&secret::catalog(), say)
    }
    fn at(&self, places: &[u64]) -> std::io::Result<Vec<Option<File>>> {
        let all = Catalog::at(&secret::catalog(), places)?;
        Ok(all
            .into_iter()
            .map(|e| filelist::cataloged_file(e?))
            .collect())
    }
    fn lists(&self) -> Vec<Stamp> {
        vec![Stamp::of(&secret::catalog())]
    }
}

/// `POST secret/list`, `secret/chosen` and `secret/ids`: as `files/list`,
/// `files/chosen` and `files/ids`.
pub fn list(_in: &Hold, b: &Value) -> Result<Response, Fail> {
    live_finder::answer(SECRET, b, ask(b)?, &Inside, &|_| {})
}

pub fn chosen(_in: &Hold, b: &Value) -> Result<Response, Fail> {
    live_finder::counted(SECRET, b, &choice(b)?, &Inside)
}

pub fn ids(_in: &Hold, b: &Value) -> Result<Response, Fail> {
    live_finder::range(SECRET, b, &Inside)
}

fn choice(b: &Value) -> Result<Picked<Filter>, Fail> {
    picked(&b["picked"], &|g| ask(g).map(Filter::new))
}

/// What was chosen, and never nothing.
fn some(p: Picked<Filter>) -> Result<Picked<Filter>, Fail> {
    if p.is_empty() {
        return Err(Fail::new("files.none", "Nothing is selected."));
    }
    Ok(p)
}

/// Every file of `all` that `p` names.
fn named(
    p: &Picked<Filter>,
    all: filelist::Each,
    say: &mut dyn FnMut(File),
) -> std::io::Result<()> {
    all(&mut |f| {
        if p.has(f.id(), |g| g.finds(&f)) {
            say(f);
        }
    })
}

/// `GET secret/view?at=<JSON list>`: as `files/view`, but only what the
/// screen can show by itself: the photo service makes no pictures of these.
pub fn view(_in: &Hold, req: &Request) -> Result<Response, Fail> {
    if !dest_ok(req) {
        return Err(Fail::new(
            "request.forbidden",
            "This request is only allowed from the ALPArchive screen.",
        ));
    }
    let at = query_param(&req.query, "at")
        .and_then(|p| serde_json::from_str::<Value>(&p).ok())
        .unwrap_or_default();
    show(&secret::files(), &place(&at)?, false)
}

/// `POST secret/remove {at}`: delete one file for good.
pub fn remove(way: &Hold, b: &Value) -> Result<Response, Fail> {
    secret::remove(way, &place(&b["at"])?)?;
    Ok(Response::json(200, &json!({})))
}

/// Every file of `all` that `picked` gives, and what belongs to a photo or
/// video of those: the same name but for its last extension (the video of a
/// live photo, its RAW), or its whole name and one more (`.xmp`). One left
/// behind would tell what was moved. A photo of the gallery has no folder:
/// there it is one of the same device and day.
fn with_companions(
    picked: filelist::Each,
    all: filelist::Each,
    say: &mut dyn FnMut(File),
) -> std::io::Result<()> {
    // Two numbers a file, not its name: there can be a million.
    let short = |f: &File, name: &str| {
        let mut h = std::hash::DefaultHasher::new();
        match &f.key {
            Key::Archive(at) => at.parent().hash(&mut h),
            Key::Gallery(_) => (&f.device, f.day.map(|d| d.day_folder())).hash(&mut h),
        }
        name.to_lowercase().hash(&mut h);
        h.finish()
    };
    let base = |f: &File| {
        f.name
            .rsplit_once('.')
            .map_or(f.name.clone(), |(b, _)| b.into())
    };
    let one = |k: &Key| {
        let mut h = std::hash::DefaultHasher::new();
        k.hash(&mut h);
        h.finish()
    };
    let (mut these, mut names) = (HashSet::new(), HashSet::new());
    picked(&mut |f| {
        these.insert(one(&f.key));
        if matches!(f.kind, Kind::Photo | Kind::Video) {
            names.insert(short(&f, &base(&f)));
            names.insert(short(&f, &f.name));
        }
    })?;
    all(&mut |f| {
        if these.contains(&one(&f.key)) || names.contains(&short(&f, &base(&f))) {
            say(f);
        }
    })
}

/// `POST secret/move/find {picked}`: how many files that would move, with
/// what belongs to them.
pub fn find_move(_in: &Hold, b: &Value) -> Result<Response, Fail> {
    let p = some(live_finder::archive_picked(&b["picked"])?)?;
    let (mut files, mut bytes) = (0u64, 0u64);
    to_move(&p, &mut |f| {
        files += 1;
        bytes += f.size;
    })
    .map_err(filelist::unread)?;
    Ok(Response::json(
        200,
        &json!({"files": files, "bytes": bytes}),
    ))
}

fn to_move(p: &Picked<Filter>, say: &mut dyn FnMut(File)) -> std::io::Result<()> {
    with_companions(
        &mut |say| named(p, &mut |s| live_files::each(s), say),
        &mut |say| live_files::each(say),
        say,
    )
}

/// `POST secret/move {picked}`: move files of the archive into the folder.
pub fn start_move(way: Hold, b: &Value) -> Result<Response, Fail> {
    let p = some(live_finder::archive_picked(&b["picked"])?)?;
    secret_move::start(
        way,
        Box::new(move |say| to_move(&p, say)),
        Box::new(live_files::fresh),
    )?;
    Ok(Response::json(202, &json!({})))
}

/// Go on with a move that was cut off.
pub fn go_on(way: Hold) -> Result<bool, Fail> {
    secret_move::go_on(way, Box::new(live_files::fresh))
}

/// `POST secret/out {media, picked}`: copy files out of the folder to a disk.
pub fn out(way: Hold, b: &Value) -> Result<Response, Fail> {
    let media = b["media"]
        .as_str()
        .filter(|m| m.len() <= 1000)
        .ok_or_else(|| Fail::new("request.json", "\"media\" is missing."))?
        .to_string();
    let p = some(choice(b)?)?;
    let (mut n, mut bytes) = (0u64, 0u64);
    named(&p, &mut |s| each(s), &mut |f| {
        n += 1;
        bytes += f.size;
    })
    .map_err(filelist::unread)?;
    export::start(
        &media,
        export::All::Known(n, bytes),
        Box::new(move |copy| {
            let mut go_on = true;
            named(&p, &mut |s| each(s), &mut |f| go_on = go_on && copy(f))
        }),
        Some(way),
    )?;
    Ok(Response::json(202, &json!({})))
}

/// `state.import` or `state.export` while the folder is not open for who
/// asks: numbers, and nothing that names a file, a folder or a disk.
pub fn hide(v: &mut Value) {
    if v["secret"] == true
        && let Some(o) = v.as_object_mut()
    {
        for k in ["label", "folders", "into", "media", "folder"] {
            o.remove(k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_names_what_it_moves() {
        for b in [
            json!({}),
            json!({"picked": []}),
            json!({"picked": [["-", {}]]}),
        ] {
            let p = live_finder::archive_picked(&b["picked"]);
            assert!(p.and_then(some).is_err(), "never the whole archive: {b}");
        }
        let b = json!({"picked": [["+", {"place": "all", "path": ["Pixel"]}]]});
        assert!(some(choice(&b).unwrap()).is_ok());
        // Only the person's own folders, and no way out of them.
        for at in [
            json!([".alp-secret", "data"]),
            json!(["immich", "upload", "x"]),
            json!(["Cameras", "..", "x"]),
            json!(["Cameras"]),
            json!("Cameras/x"),
        ] {
            assert!(place(&at).is_err());
        }
    }

    #[test]
    fn what_belongs_to_a_photo_goes_with_it() {
        let f = |at: &str| {
            File::new(
                Key::Archive(at.into()),
                at.rsplit('/').next().unwrap(),
                1,
                None,
            )
        };
        let all = [
            "Cameras/a/IMG_1.HEIC",
            "Cameras/a/IMG_1.MOV",
            "Cameras/a/img_1.heic.xmp",
            "Cameras/a/IMG_10.HEIC",
            "Cameras/b/IMG_1.MOV",
            "Cameras/a/IMG_1.1.JPG",
        ];
        let mut got = Vec::new();
        with_companions(
            &mut |say| {
                say(f(all[0]));
                Ok(())
            },
            &mut |say| {
                all.iter().for_each(|a| say(f(a)));
                Ok(())
            },
            &mut |f| got.push(f.key),
        )
        .unwrap();
        let want: Vec<Key> = all[..3].iter().map(|a| Key::Archive((*a).into())).collect();
        assert_eq!(got, want);
        // Names with dots of their own are not all one.
        let all = [
            "Other/x/Image at 10.15.32.jpeg",
            "Other/x/Image at 10.47.09.jpeg",
        ];
        let mut n = 0;
        with_companions(
            &mut |say| {
                say(f(all[0]));
                Ok(())
            },
            &mut |say| {
                all.iter().for_each(|a| say(f(a)));
                Ok(())
            },
            &mut |_| n += 1,
        )
        .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn a_closed_folder_names_nothing() {
        let mut v = json!({"secret": true, "phase": "running", "files": 3, "label": "CARD",
            "media": "usb-1", "folders": [{"name": ["Trip"]}], "into": {"first": ["Cameras"]}});
        hide(&mut v);
        assert_eq!(v, json!({"secret": true, "phase": "running", "files": 3}));
        let mut v = json!({"secret": false, "label": "CARD"});
        hide(&mut v);
        assert_eq!(v["label"], "CARD");
    }
}
