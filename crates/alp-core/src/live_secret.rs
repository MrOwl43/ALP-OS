// SPDX-License-Identifier: AGPL-3.0-or-later
//! The open Secret folder in alpd (ADR 0037): its files as the Files page
//! shows the archive's, and what goes into and out of it. Who may ask is
//! decided in `live_api`; every function here gets the way in
//! ([`Hold`]) that `alp_live::secret::enter` gave.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use alp_live::fail::Fail;
use alp_live::filelist::{self, Ask, File, Key, Kind};
use alp_live::secret::{self, Hold};
use alp_live::{export, secret_move};
use serde_json::{Value, json};

use crate::console::{Request, Response};
use crate::live_files::{self, ask, page, place, show, sum};
use crate::live_media::{dest_ok, query_param};

fn each(say: &mut dyn FnMut(File)) -> std::io::Result<()> {
    filelist::cataloged(&secret::catalog(), say)
}

/// `POST secret/list`: as `files/list`.
pub fn list(_in: &Hold, b: &Value) -> Result<Response, Fail> {
    Ok(Response::json(
        200,
        &page(&ask(b)?, &secret::files(), &mut |say| each(say))?,
    ))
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

/// The one file a key names (`{"at": […]}` or `{"gallery": id}`), or
/// everything that the page's own words find.
fn wanted(b: &Value) -> Result<(Ask, Option<Key>), Fail> {
    let key = match &b["key"] {
        Value::Null => None,
        k => Some(match k["gallery"].as_str() {
            Some(id) => Key::Gallery(id.to_string()),
            None => Key::Archive(place(&k["at"])?),
        }),
    };
    let a = ask(b)?;
    // "Everything" is never what a page without words means here.
    if key.is_none()
        && a.path.is_empty()
        && a.search.trim().is_empty()
        && a.kind.is_none()
        && a.format.is_none()
        && a.device.is_none()
    {
        return Err(Fail::new(
            "request.json",
            "Choose a file or a folder to move.",
        ));
    }
    Ok((a, key))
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

/// `POST secret/move/find`, asked as `secret/move`: how many files that
/// would move, with what belongs to them.
pub fn find_move(_in: &Hold, b: &Value) -> Result<Response, Fail> {
    let (a, key) = wanted(b)?;
    let (mut files, mut bytes) = (0u64, 0u64);
    to_move(&a, key.as_ref(), &mut |f| {
        files += 1;
        bytes += f.size;
    })
    .map_err(filelist::unread)?;
    Ok(Response::json(
        200,
        &json!({"files": files, "bytes": bytes}),
    ))
}

fn to_move(a: &Ask, key: Option<&Key>, say: &mut dyn FnMut(File)) -> std::io::Result<()> {
    with_companions(
        &mut |say| match key {
            Some(k) => live_files::each(&mut |f| {
                if f.key == *k {
                    say(f);
                }
            }),
            None => filelist::found(a, &mut |s| live_files::each(s), say),
        },
        &mut |say| live_files::each(say),
        say,
    )
}

/// `POST secret/move {key}` or `{path, search, kind, format, device}`: move
/// files of the archive into the folder.
pub fn start_move(way: Hold, b: &Value) -> Result<Response, Fail> {
    let (a, key) = wanted(b)?;
    secret_move::start(
        way,
        Box::new(move |say| to_move(&a, key.as_ref(), say)),
        Box::new(live_files::fresh),
    )?;
    Ok(Response::json(202, &json!({})))
}

/// `POST secret/find {path, search, kind, device}`: as `files/export/find`.
pub fn find(_in: &Hold, b: &Value) -> Result<Response, Fail> {
    let a = ask(b)?;
    let (files, bytes) = sum(&a, &mut |say| each(say)).map_err(filelist::unread)?;
    let mut devices = std::collections::BTreeSet::new();
    each(&mut |f| {
        if devices.len() < 200 && !devices.contains(&f.device) {
            devices.insert(f.device);
        }
    })
    .map_err(filelist::unread)?;
    Ok(Response::json(
        200,
        &json!({"files": files, "bytes": bytes, "devices": devices}),
    ))
}

/// Go on with a move that was cut off.
pub fn go_on(way: Hold) -> Result<bool, Fail> {
    secret_move::go_on(way, Box::new(live_files::fresh))
}

/// `POST secret/out {media, path, search, kind, format, device}` or `{media,
/// key}`: copy files out of the folder to a disk.
pub fn out(way: Hold, b: &Value) -> Result<Response, Fail> {
    let media = b["media"]
        .as_str()
        .filter(|m| m.len() <= 1000)
        .ok_or_else(|| Fail::new("request.json", "\"media\" is missing."))?
        .to_string();
    let one = match &b["key"] {
        Value::Null => None,
        k => Some(Key::Archive(place(&k["at"])?)),
    };
    let a = ask(b)?;
    let files = move |say: &mut dyn FnMut(File)| match &one {
        Some(k) => each(&mut |f| {
            if f.key == *k {
                say(f);
            }
        }),
        None => filelist::found(&a, &mut |s| each(s), say),
    };
    let all = sum(&Ask::default(), &mut |say| files(say)).map_err(filelist::unread)?;
    export::start(
        &media,
        export::All::Known(all.0, all.1),
        Box::new(move |copy| {
            let mut go_on = true;
            files(&mut |f| go_on = go_on && copy(f))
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
        assert!(wanted(&json!({})).is_err(), "never the whole archive");
        assert!(wanted(&json!({"search": "  "})).is_err());
        assert!(wanted(&json!({"path": ["Photos"]})).is_ok());
        let k = wanted(&json!({"key": {"gallery": "x"}})).unwrap().1;
        assert_eq!(k, Some(Key::Gallery("x".into())));
        // Only the person's own folders, and no way out of them.
        for at in [
            json!([".alp-secret", "data"]),
            json!(["immich", "upload", "x"]),
            json!(["Cameras", "..", "x"]),
            json!(["Cameras"]),
            json!("Cameras/x"),
        ] {
            assert!(wanted(&json!({"key": {"at": at}})).is_err());
        }
    }

    #[test]
    fn what_belongs_to_a_photo_goes_with_it() {
        let f = |at: &str| File {
            key: Key::Archive(at.into()),
            name: at.rsplit('/').next().unwrap().into(),
            kind: filelist::Kind::of(at),
            size: 1,
            day: None,
            device: String::new(),
            from: String::new(),
            tags: Vec::new(),
            store: None,
            live: None,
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
