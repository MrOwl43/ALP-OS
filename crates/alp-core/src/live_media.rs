// SPDX-License-Identifier: AGPL-3.0-or-later
//! Live UI 0.2.5 stage F, "Files" (feature `media_files`): read-only
//! browsing of external disks over the console API, on top of
//! `alp_live::media` (docs/plans/live-ui-0.2.5-stage-f.md; Security and
//! Network Expert, ux-0.2.4-security-review.md section 4, and the stage F
//! review notes).
//!
//! - The screen names a disk only by the opaque id from `state.media`, and a
//!   path only as a list of names the server listed. Each name is checked
//!   here (no `/`, no `.` or `..`, no NUL) and again by `media::components`;
//!   every lookup is `O_NOFOLLOW`, one name at a time.
//! - Every call checks the disk's role again (`media::mount_ro` resolves the
//!   id and re-runs the checks), because disks can be swapped between calls.
//! - Files are served only for the kinds the screen previews, by an
//!   allow-list of extensions, never by what the file says it is, with
//!   `nosniff`, `Content-Disposition: inline`, a sandbox CSP and no caching.
//!   Large files are served in byte ranges (video needs `Range`), never
//!   read whole into memory.
//! - Paths and file names are never logged: only the disk id and the kind of
//!   failure.

use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use alp_live::fail::Fail;
use alp_live::{index, logsave, media};
use serde_json::{Value, json};

use crate::board::Board;
use crate::console::{Request, Response};

/// Most bytes one answer carries. A larger file is read in ranges.
pub const CHUNK: u64 = 4 << 20;
/// A file asked for without `Range` is sent whole only up to this size
/// (photos); anything larger needs `Range` (video does that by itself).
pub const WHOLE_MAX: u64 = 32 << 20;
/// Text is shown only as a preview: the UI reads the first 256 KiB
/// (`TEXT_MAX` in ui/live/app.js), so a text answer never carries more,
/// with or without `Range`.
pub const TEXT_MAX: u64 = 256 << 10;
/// How long `state.media` reuses its last look (the list runs `blkid` on
/// every external partition; the screen polls the state every second).
const LIST_TTL: Duration = Duration::from_secs(5);
/// And how long the state waits for a new one.
const LIST_WAIT: Duration = Duration::from_secs(2);

/// The content type for a file name, from its extension only, or `None`
/// for every kind of file the screen does not preview (svg and html never).
pub fn content_type(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "jpg" | "jpeg" | "jpe" | "jfif" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "mp4" | "m4v" | "insv" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        // Text the screen previews as text (review N1): always plain text,
        // never what the file says it is (nosniff and the sandbox CSP).
        "txt" | "log" | "md" | "csv" | "json" | "xml" | "ini" | "cfg" | "conf" | "nfo" => {
            "text/plain; charset=utf-8"
        }
        _ => return None,
    })
}

fn bad_path() -> Fail {
    Fail::new("media.path", "That is not a file or folder on this disk.")
}

/// A path from the screen: a JSON list of names, each one a single name.
pub fn path_names(v: &Value) -> Result<Vec<String>, Fail> {
    let a = v.as_array().ok_or_else(bad_path)?;
    if a.len() > 64 {
        return Err(bad_path());
    }
    a.iter()
        .map(|n| {
            let n = n.as_str().ok_or_else(bad_path)?;
            if n.is_empty() || n == "." || n == ".." || n.contains(['/', '\0']) || n.len() > 255 {
                return Err(bad_path());
            }
            Ok(n.to_string())
        })
        .collect()
}

fn media_id(b: &Value) -> Result<String, Fail> {
    b.get("media")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| Fail::new("request.json", "\"media\" must be text."))
}

/// The last look of [`state`].
static LAST: LazyLock<Arc<Board<Value>>> = LazyLock::new(Arc::default);

/// `state.media`: the external partitions with their id and verdict
/// (`refused` is the reason a disk is not opened, shown as text only).
/// Another thread asks the disks: one that hangs on reading, or that takes
/// long to open, must not hold the whole state (review 2026-12-25, R3). The
/// list is then the last one.
pub fn state() -> Value {
    LAST.ask(LIST_TTL, LIST_WAIT, look)
        .map_or_else(|| json!([]), |c| Value::clone(&c.value))
}

fn look() -> Value {
    // What a look that failed shows once more (audit K008-11): the disks did
    // not all go because one of them was slow.
    static KEPT: Mutex<Option<Value>> = Mutex::new(None);
    let kept = || {
        KEPT.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    match media::list() {
        Ok(list) => {
            let v: Value = list
                .iter()
                .map(|m| {
                    json!({"id": m.id, "kind": m.kind, "label": m.label, "fs_type": m.fs_type,
                       "size_bytes": m.size_bytes, "mounted": m.mounted, "refused": m.refused})
                })
                .collect::<Vec<_>>()
                .into();
            *kept() = Some(v.clone());
            v
        }
        Err(f) => {
            eprintln!("alpd: media list: {}", f.key);
            kept().take().unwrap_or_else(|| json!([]))
        }
    }
}

/// The next `state` looks again (after open and eject, so "mounted" and
/// the ids are current).
fn forget_state() {
    LAST.forget();
}

/// `POST media/open {media}`: mount the disk read-only, and say how much
/// room it has.
pub fn open(b: &Value) -> Result<Response, Fail> {
    let id = media_id(b)?;
    let m = media::mount_ro(&id)?;
    let free = index::usage(&m.root.to_string_lossy()).map(|(_, free)| free);
    forget_state();
    Ok(Response::json(200, &json!({ "free_bytes": free })))
}

/// `POST media/list {media, path, offset}`: one page of a folder.
pub fn list(b: &Value) -> Result<Response, Fail> {
    let id = media_id(b)?;
    let names = path_names(b.get("path").unwrap_or(&json!([])))?;
    let offset = b
        .get("offset")
        .map(|o| {
            o.as_u64()
                .ok_or_else(|| Fail::new("request.json", "\"offset\" must be a number."))
        })
        .transpose()?
        .unwrap_or(0);
    let m = media::opened(&id)?;
    let l = m.walk(
        &names.join("/"),
        usize::try_from(offset).unwrap_or(usize::MAX),
    )?;
    Ok(Response::json(
        200,
        &json!({
            "entries": l.entries.iter().map(|e| json!({"name": e.name, "dir": e.dir, "size_bytes": e.size_bytes})).collect::<Vec<_>>(),
            "truncated": l.truncated,
            "skipped": l.skipped,
        }),
    ))
}

/// `POST media/eject {media}`.
pub fn eject(b: &Value) -> Result<Response, Fail> {
    let id = media_id(b)?;
    if alp_live::importjob::uses(&id) {
        return Err(Fail::new(
            "media.busy",
            "Photos are being imported from this disk. Stop the import first, then eject it.",
        ));
    }
    media::eject(&id)?;
    forget_state();
    Ok(Response::json(200, &json!({})))
}

/// `POST log/save {media, messages}`: the screen's messages as a text file on
/// the disk. Only names come in, never text ([`logsave`]). `known`: is it
/// one of alpd's errors? `zone`: the time zone of the screen.
pub fn log_save(
    b: &Value,
    known: &dyn Fn(&str) -> bool,
    zone: Option<&str>,
) -> Result<Response, Fail> {
    let id = media_id(b)?;
    let messages: Vec<logsave::Message> = b["messages"]
        .as_array()
        .filter(|l| l.len() <= logsave::MOST)
        .ok_or_else(|| Fail::new("request.json", "\"messages\" must be a list."))?
        .iter()
        .filter_map(|m| logsave::Message::read(m, known))
        .collect();
    // The offset is asked once for every hour there is: it changes on the
    // hour, in the middle of a day.
    let days = std::cell::RefCell::new(std::collections::HashMap::new());
    let offset = |t: u64| {
        *days.borrow_mut().entry(t / 3600).or_insert_with(|| {
            zone.and_then(|z| alp_live::clock::zone_offset(z, t).ok())
                .unwrap_or(0)
        })
    };
    let file = logsave::save(&id, &messages, &offset)?;
    forget_state();
    Ok(Response::json(200, &json!({"file": file})))
}

/// `POST report/save {media}`: the report for whoever helps, as a text file
/// on the disk.
pub fn report_save(b: &Value, zone: Option<&str>) -> Result<Response, Fail> {
    let id = media_id(b)?;
    let offset = |t: u64| {
        zone.and_then(|z| alp_live::clock::zone_offset(z, t).ok())
            .unwrap_or(0)
    };
    let file = logsave::save_report(&id, &alp_live::live::report_text(), &offset)?;
    forget_state();
    Ok(Response::json(200, &json!({"file": file})))
}

/// `%XX` decoding of one query value (`encodeURIComponent`); `None` on a
/// broken escape or text that is not UTF-8.
pub fn url_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub(crate) fn query_param(q: &str, key: &str) -> Option<String> {
    q.split('&')
        .find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == key))
        .and_then(|(_, v)| url_decode(v))
}

/// A single byte range of a file of `size` bytes: `(start, end)`, end
/// inclusive, at most `cap` bytes long. `Ok(None)`: no `Range` header.
/// `Err(())`: not satisfiable (416).
#[allow(clippy::result_unit_err)]
pub fn byte_range(header: Option<&str>, size: u64, cap: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(h) = header else { return Ok(None) };
    let spec = h.trim().strip_prefix("bytes=").ok_or(())?;
    if spec.contains(',') || size == 0 {
        return Err(());
    }
    let (a, z) = spec.split_once('-').ok_or(())?;
    let (start, end) = match (a.trim(), z.trim()) {
        ("", n) => {
            let n: u64 = n.parse().map_err(|_| ())?;
            if n == 0 {
                return Err(());
            }
            (size.saturating_sub(n), size - 1)
        }
        (s, "") => (s.parse().map_err(|_| ())?, size - 1),
        (s, e) => (
            s.parse().map_err(|_| ())?,
            e.parse::<u64>().map_err(|_| ())?.min(size - 1),
        ),
    };
    if start > end || start >= size {
        return Err(());
    }
    Ok(Some((start, end.min(start + cap.max(1) - 1))))
}

/// Headers of a file answer; the console adds `Cache-Control: no-store`
/// and `X-Content-Type-Options: nosniff` to every answer (console.rs).
pub(crate) fn file_headers(size: u64, range: Option<(u64, u64)>) -> Vec<(&'static str, String)> {
    let mut h = vec![
        ("Content-Disposition", "inline".to_string()),
        (
            "Content-Security-Policy",
            "sandbox; default-src 'none'".to_string(),
        ),
        ("Accept-Ranges", "bytes".to_string()),
    ];
    if let Some((s, e)) = range {
        h.push(("Content-Range", format!("bytes {s}-{e}/{size}")));
    }
    h
}

/// A picture without a small one inside is sent whole up to this size.
const SMALL_MAX: u64 = 3 << 20;
/// Where a camera puts the small picture: in the first part of the file.
const SMALL_HEAD: u64 = 128 << 10;

/// A small picture of a photo for a grid, without reading the photo: the one
/// the camera put inside it, or the photo itself when that is small too.
pub(crate) fn small_picture(mut f: std::fs::File, ct: &'static str) -> Result<Response, Fail> {
    let none = || Fail::new("media.type", "There is no small picture of this file.");
    if !ct.starts_with("image/") {
        return Err(none());
    }
    let unreadable = |e: std::io::Error| {
        eprintln!("alpd: small picture: {}", e.kind());
        Fail::new("media.unreadable", "This file could not be read.")
    };
    let mut body = Vec::new();
    let size = f.metadata().map_err(unreadable)?.len();
    (&mut f)
        .take(SMALL_HEAD)
        .read_to_end(&mut body)
        .map_err(unreadable)?;
    let mut ct = ct;
    if let Some(small) = camera_small(&body) {
        // The small picture lies as the camera was held; how to turn it is
        // written only beside it.
        ct = match camera_turned(&body) {
            90 => "image/jpeg; turn=90",
            180 => "image/jpeg; turn=180",
            270 => "image/jpeg; turn=270",
            _ => "image/jpeg",
        };
        body = small.to_vec();
    } else if size <= SMALL_MAX {
        f.take(SMALL_MAX)
            .read_to_end(&mut body)
            .map_err(unreadable)?;
    } else {
        return Err(none());
    }
    Ok(Response {
        status: 200,
        content_type: ct,
        headers: file_headers(body.len() as u64, None),
        body,
    })
}

/// The Exif part of a JPEG (`b`: the file's beginning), after its name.
fn exif(b: &[u8]) -> Option<&[u8]> {
    let mut at = 2;
    if b.get(..2)? != [0xff, 0xd8] {
        return None;
    }
    while let [0xff, kind, hi, lo] = *b.get(at..at + 4)? {
        let len = usize::from(u16::from_be_bytes([hi, lo])).max(2);
        // The picture itself begins: no more notes.
        if kind == 0xda {
            return None;
        }
        let part = b.get(at + 4..at + 2 + len)?;
        if kind == 0xe1
            && let Some(p) = part.strip_prefix(b"Exif\0\0")
        {
            return Some(p);
        }
        at += 2 + len;
    }
    None
}

/// The JPEG inside the Exif part. Only finds where it starts and ends; what
/// is in it is read by the screen.
fn camera_small(b: &[u8]) -> Option<&[u8]> {
    let part = exif(b)?;
    // Where the notes say it is; the first and last mark in them can belong
    // to two pictures (audit K008-13).
    if let Some(p) = camera_small_at(part) {
        return Some(p);
    }
    let start = part.windows(3).position(|w| w == [0xff, 0xd8, 0xff])?;
    let end = part.windows(2).rposition(|w| w == [0xff, 0xd9])? + 2;
    part.get(start..end).filter(|p| p.len() > 100)
}

/// The small picture's place and length, from the second list of the notes.
fn camera_small_at(e: &[u8]) -> Option<&[u8]> {
    let little = e.starts_with(b"II");
    let two = |at: usize| {
        let b = <[u8; 2]>::try_from(e.get(at..at.checked_add(2)?)?).ok()?;
        Some(if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let four = |at: usize| {
        let b = <[u8; 4]>::try_from(e.get(at..at.checked_add(4)?)?).ok()?;
        usize::try_from(if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
        .ok()
    };
    let first = four(4)?;
    let second = four(first.checked_add(2 + usize::from(two(first)?) * 12)?)?;
    let entry = |tag: u16| {
        (0..usize::from(two(second)?).min(200))
            .filter_map(|n| second.checked_add(2 + n * 12))
            .find(|at| two(*at) == Some(tag))
            .and_then(|at| four(at + 8))
    };
    let (at, len) = (entry(0x0201)?, entry(0x0202)?);
    e.get(at..at.checked_add(len)?)
        .filter(|p| p.len() > 100 && p.starts_with(&[0xff, 0xd8, 0xff]))
}

/// How far the photo has to be turned to the right (0, 90, 180, 270).
fn camera_turned(b: &[u8]) -> u16 {
    let read = || {
        let e = exif(b)?;
        let little = e.starts_with(b"II");
        let two = |at: usize| {
            let b = <[u8; 2]>::try_from(e.get(at..at + 2)?).ok()?;
            Some(if little {
                u16::from_le_bytes(b)
            } else {
                u16::from_be_bytes(b)
            })
        };
        let (a, z) = (usize::from(two(4)?), usize::from(two(6)?));
        let list = if little { a | z << 16 } else { a << 16 | z };
        (0..usize::from(two(list)?).min(200))
            .map(|n| list + 2 + n * 12)
            .find(|at| two(*at) == Some(0x0112))
            .and_then(|at| two(at + 8))
    };
    match read() {
        Some(3) => 180,
        Some(6) => 90,
        Some(8) => 270,
        _ => 0,
    }
}

/// `Sec-Fetch-Dest`, when the browser sends it, is an image, a video or a
/// fetch: the file is never a page of its own (stage F review F3).
pub fn dest_ok(req: &Request) -> bool {
    req.header("sec-fetch-dest")
        .is_none_or(|d| matches!(d, "image" | "video" | "empty"))
}

/// `GET media/file?media=<id>&path=<JSON list>`: a file for the preview,
/// only from a disk that is open now (review F2).
pub fn file(req: &Request) -> Result<Response, Fail> {
    if !dest_ok(req) {
        return Err(Fail::new(
            "request.forbidden",
            "This request is only allowed from the ALPArchive screen.",
        ));
    }
    let id = query_param(&req.query, "media")
        .ok_or_else(|| Fail::new("request.json", "\"media\" is missing."))?;
    let path: Value = query_param(&req.query, "path")
        .and_then(|p| serde_json::from_str(&p).ok())
        .ok_or_else(bad_path)?;
    let names = path_names(&path)?;
    let last = names.last().ok_or_else(bad_path)?;
    let ct = content_type(last)
        .ok_or_else(|| Fail::new("media.type", "This kind of file cannot be opened here."))?;
    let m = media::opened(&id)?;
    let mut f = m.open(&names.join("/"))?;
    if query_param(&req.query, "small").is_some() {
        return small_picture(f, ct);
    }
    let unreadable = |e: std::io::Error| {
        eprintln!("alpd: media file on {id}: {}", e.kind());
        Fail::new("media.unreadable", "This file could not be read.")
    };
    let size = f.metadata().map_err(unreadable)?.len();
    let (cap, whole) = if ct.starts_with("text/") {
        (TEXT_MAX, TEXT_MAX)
    } else {
        (CHUNK, WHOLE_MAX)
    };
    let range = match byte_range(req.header("range"), size, cap) {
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
        None if size <= whole => (0, size),
        None => {
            return Err(Fail::new(
                "media.too_large",
                "This file is too large to show here.",
            ));
        }
    };
    f.seek(SeekFrom::Start(start)).map_err(unreadable)?;
    let mut body = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    f.take(len).read_to_end(&mut body).map_err(unreadable)?;
    Ok(Response {
        status: if range.is_some() { 206 } else { 200 },
        content_type: ct,
        headers: file_headers(size, range),
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_small_picture_a_camera_put_inside() {
        let small = [&[0xff, 0xd8, 0xff, 0xdb][..], &[7; 200], &[0xff, 0xd9]].concat();
        // Turned by 90 degrees (6), one entry in the list at 8.
        let list = [
            &[0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0][..],
            &[0; 4],
        ]
        .concat();
        let exif = [
            b"Exif\0\0MM\0*\0\0\0\x08".as_slice(),
            &list,
            &small,
            &[0; 9],
        ]
        .concat();
        let part = |kind: u8, p: &[u8]| {
            let mut v = vec![0xff, kind];
            v.extend(u16::try_from(p.len() + 2).unwrap().to_be_bytes());
            v.extend(p);
            v
        };
        let jpeg = |parts: &[Vec<u8>]| [&[0xff, 0xd8][..], &parts.concat(), &[0; 50]].concat();
        let good = jpeg(&[part(0xe0, b"JFIF\0"), part(0xe1, &exif)]);
        assert_eq!(camera_small(&good), Some(&small[..]));
        assert_eq!(camera_turned(&good), 90);
        assert_eq!(camera_turned(b"\xff\xd8"), 0);
        // Without one, cut off, or not a JPEG: none, and never a panic.
        assert_eq!(camera_small(&jpeg(&[part(0xe0, b"JFIF\0")])), None);
        assert_eq!(
            camera_small(&jpeg(&[part(0xda, b""), part(0xe1, &exif)])),
            None
        );
        for n in 0..good.len() {
            let _ = (camera_small(&good[..n]), camera_turned(&good[..n]));
        }
        assert_eq!(camera_small(&[0xff, 0xd8, 0xff, 0xe1, 0, 0, 0, 0]), None);
        assert_eq!(camera_small(b"\x89PNG"), None);
    }

    #[test]
    fn only_previewed_kinds_by_extension() {
        assert_eq!(content_type("IMG_1001.JPG"), Some("image/jpeg"));
        assert_eq!(content_type("clip.MOV"), Some("video/quicktime"));
        assert_eq!(
            content_type("readme.txt"),
            Some("text/plain; charset=utf-8")
        );
        for n in [
            "a.svg",
            "a.html",
            "a.htm",
            "a.exe",
            "a.pdf",
            "noext",
            "a.txt.html",
            ".jpg.",
        ] {
            assert_eq!(content_type(n), None, "{n}");
        }
    }

    #[test]
    fn path_names_are_single_names() {
        assert_eq!(
            path_names(&json!(["DCIM", "100CANON"])).unwrap(),
            vec!["DCIM", "100CANON"]
        );
        assert_eq!(path_names(&json!([])).unwrap(), Vec::<String>::new());
        for bad in [
            json!([".."]),
            json!(["."]),
            json!([""]),
            json!(["a/b"]),
            json!(["a\u{0}"]),
            json!("DCIM"),
            json!([1]),
            json!(vec!["a"; 65]),
        ] {
            assert!(path_names(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn files_are_never_a_page_of_their_own() {
        let req = |d: Option<&str>| Request {
            method: "GET".into(),
            path: "/api/v1/live/media/file".into(),
            query: String::new(),
            headers: d
                .map(|d| vec![("sec-fetch-dest".to_string(), d.to_string())])
                .unwrap_or_default(),
            body: zeroize::Zeroizing::default(),
        };
        for ok in [None, Some("image"), Some("video"), Some("empty")] {
            assert!(dest_ok(&req(ok)), "{ok:?}");
        }
        for no in ["document", "iframe", "frame", "object", "embed", "script"] {
            assert!(!dest_ok(&req(Some(no))), "{no}");
        }
    }

    #[test]
    fn query_values_decode_strictly() {
        assert_eq!(
            url_decode("%5B%22DCIM%22%5D").as_deref(),
            Some("[\"DCIM\"]")
        );
        assert_eq!(url_decode("%zz"), None);
        assert_eq!(url_decode("%4"), None);
        assert_eq!(url_decode("%ff"), None, "not UTF-8");
        assert_eq!(
            query_param("media=ab12&path=%5B%22a%22%5D", "path").as_deref(),
            Some("[\"a\"]")
        );
        assert_eq!(query_param("xmedia=1", "media"), None);
    }

    #[test]
    fn ranges_are_single_bounded_and_checked() {
        let s = 10 * CHUNK;
        assert_eq!(byte_range(None, s, CHUNK), Ok(None));
        assert_eq!(byte_range(Some("bytes=0-99"), s, CHUNK), Ok(Some((0, 99))));
        assert_eq!(
            byte_range(Some("bytes=0-"), s, CHUNK),
            Ok(Some((0, CHUNK - 1))),
            "capped"
        );
        assert_eq!(
            byte_range(Some("bytes=-100"), s, CHUNK),
            Ok(Some((s - 100, s - 1)))
        );
        assert_eq!(
            byte_range(Some("bytes=5-1000000000000"), 50, CHUNK),
            Ok(Some((5, 49)))
        );
        for bad in [
            "bytes=0-1,5-6",
            "bytes=60-",
            "bytes=9-3",
            "items=0-1",
            "bytes=-0",
            "bytes=x-",
        ] {
            assert_eq!(byte_range(Some(bad), 50, CHUNK), Err(()), "{bad}");
        }
        assert_eq!(byte_range(Some("bytes=0-"), 0, CHUNK), Err(()));
        // Text: the preview cap, also for a request that asks for more.
        assert_eq!(
            byte_range(Some("bytes=0-"), s, TEXT_MAX),
            Ok(Some((0, TEXT_MAX - 1)))
        );
        assert_eq!(
            byte_range(Some("bytes=0-262143"), 20 << 30, TEXT_MAX),
            Ok(Some((0, 262_143))),
            "the UI's own request"
        );
    }

    #[test]
    fn file_answers_carry_the_safety_headers() {
        let h = file_headers(100, Some((0, 9)));
        let get = |k: &str| h.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("Content-Disposition"), Some("inline"));
        assert_eq!(
            get("Content-Security-Policy"),
            Some("sandbox; default-src 'none'")
        );
        assert_eq!(get("Content-Range"), Some("bytes 0-9/100"));
    }
}
