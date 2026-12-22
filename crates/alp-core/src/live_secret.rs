// SPDX-License-Identifier: AGPL-3.0-or-later
//! The open Secret folder in alpd (ADR 0037): its files as the Files page
//! shows the archive's, and what goes into and out of it. Who may ask is
//! decided in `live_api`; every function here gets the way in
//! ([`Hold`]) that `alp_live::secret::enter` gave.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use alp_live::fail::Fail;
use alp_live::filelist::{self, Ask, File, Key};
use alp_live::secret::{self, Hold};
use alp_live::{export, import, secret_move};
use serde_json::{Value, json};

use crate::console::{Request, Response};
use crate::live_files::{self, ask, page, place, show, sum};
use crate::live_media::{dest_ok, query_param};

fn each(say: &mut dyn FnMut(File)) {
    filelist::cataloged(&secret::catalog(), say);
}

/// `POST secret/list`: as `files/list`.
pub fn list(_in: &Hold, b: &Value) -> Result<Response, Fail> {
    Ok(Response::json(
        200,
        &page(&ask(b)?, &secret::files(), &mut |say| each(say)),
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
    show(&secret::files(), &place(&at)?)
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

/// Every file of `all` that `picked` gives, and those beside it that belong
/// to it: the same folder and the same name before the first dot (the video
/// of a live photo, its RAW, its notes). One left behind would tell what
/// was moved.
fn with_companions(picked: filelist::Each, all: filelist::Each, say: &mut dyn FnMut(File)) {
    // Two numbers a file, not its name: there can be a million.
    let short = |k: &Key| {
        let mut h = std::hash::DefaultHasher::new();
        match k {
            Key::Gallery(id) => id.hash(&mut h),
            Key::Archive(at) => {
                at.parent().hash(&mut h);
                let name = at.file_name().unwrap_or_default().to_string_lossy();
                import::stem(&name).to_lowercase().hash(&mut h);
            }
        }
        h.finish()
    };
    let mut names = HashSet::new();
    picked(&mut |f| {
        names.insert(short(&f.key));
    });
    all(&mut |f| {
        if names.contains(&short(&f.key)) {
            say(f);
        }
    });
}

/// `POST secret/move {key}` or `{path, search, kind, format, device}`: move
/// files of the archive into the folder.
pub fn start_move(way: Hold, b: &Value) -> Result<Response, Fail> {
    let (a, key) = wanted(b)?;
    secret_move::start(
        way,
        Box::new(move |say| {
            with_companions(
                &mut |say| match &key {
                    Some(k) => live_files::each(&mut |f| {
                        if f.key == *k {
                            say(f);
                        }
                    }),
                    None => filelist::found(&a, &mut |s| live_files::each(s), say),
                },
                &mut |say| live_files::each(say),
                say,
            );
        }),
        Box::new(live_files::fresh),
    )?;
    Ok(Response::json(202, &json!({})))
}

/// `POST secret/find {path, search, kind, device}`: as `files/export/find`.
pub fn find(_in: &Hold, b: &Value) -> Result<Response, Fail> {
    let a = ask(b)?;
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
    let all = sum(&Ask::default(), &mut |say| files(say));
    export::start(
        &media,
        all,
        Box::new(move |copy| {
            let mut go_on = true;
            files(&mut |f| go_on = go_on && copy(f));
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
            name: at.into(),
            kind: filelist::Kind::of(at),
            size: 1,
            day: None,
            device: String::new(),
            store: None,
            live: None,
        };
        let all = [
            "Cameras/a/IMG_1.HEIC",
            "Cameras/a/IMG_1.MOV",
            "Cameras/a/img_1.heic.xmp",
            "Cameras/a/IMG_10.HEIC",
            "Cameras/b/IMG_1.MOV",
        ];
        let mut got = Vec::new();
        with_companions(
            &mut |say| say(f(all[0])),
            &mut |say| all.iter().for_each(|a| say(f(a))),
            &mut |f| got.push(f.name),
        );
        assert_eq!(got, all[..3]);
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
