// SPDX-License-Identifier: AGPL-3.0-or-later
//! A file of the archive in words: its kind, its day, and everything known
//! about it for its preview. Pure model, no GTK.

use serde_json::Value;

use crate::finder_view::{File, size};
use crate::i18n::Texts;

/// The device alpd gives photos nobody knows the phone of.
const OTHER_FILES: &str = "Other files";

/// What kind of file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileType {
    Photo,
    Video,
    Document,
    Other,
}

impl FileType {
    pub const ALL: [FileType; 4] = [
        FileType::Photo,
        FileType::Video,
        FileType::Document,
        FileType::Other,
    ];

    /// alpd's word for it.
    pub fn word(self) -> &'static str {
        match self {
            FileType::Photo => "photo",
            FileType::Video => "video",
            FileType::Document => "document",
            FileType::Other => "other",
        }
    }

    pub fn from_word(w: &str) -> FileType {
        FileType::ALL
            .into_iter()
            .find(|k| k.word() == w)
            .unwrap_or(FileType::Other)
    }

    /// Files of this kind, in the side menu and the filters.
    pub fn label_key(self) -> &'static str {
        match self {
            FileType::Photo => "files3.photos",
            FileType::Video => "files3.videos",
            FileType::Document => "files3.documents",
            FileType::Other => "files3.other",
        }
    }

    /// One file of it, for the list's column.
    pub fn one_key(self) -> &'static str {
        match self {
            FileType::Photo => "files3.kind.photo",
            FileType::Video => "files3.kind.video",
            FileType::Document => "files3.kind.document",
            FileType::Other => "files3.kind.other",
        }
    }
}

/// "JPEG image", "Video", "PDF document", else the word for its kind.
pub fn kind_key(kind: FileType, name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, x)| x.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "jpe" | "jfif" => "files3.kind.jpeg",
        "png" => "files3.kind.png",
        "heic" | "heif" | "hif" => "files3.kind.heic",
        "pdf" => "files3.kind.pdf",
        "xlsx" | "xls" | "ods" | "csv" | "numbers" => "files3.kind.sheet",
        "mp3" | "wav" | "m4a" | "flac" | "ogg" | "aac" => "files3.kind.audio",
        "zip" | "7z" | "rar" | "tar" | "gz" => "files3.kind.archive",
        _ => kind.one_key(),
    }
}

/// What the photo service read of a file (`files/info`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    pub size: Option<(u64, u64)>,
    pub seconds: Option<f64>,
    /// "Pixel 8 · f/1.7 · 1/320 s · ISO 50".
    pub camera: Option<String>,
    /// "Town, Country".
    pub place: Option<String>,
}

impl Facts {
    pub fn read(v: &Value) -> Facts {
        let text = |k: &str| {
            v[k].as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let size = v["width"].as_u64().zip(v["height"].as_u64());
        let mut cam: Vec<String> = text("camera").into_iter().collect();
        if let Some(f) = v["f_number"].as_f64().filter(|f| *f > 0.0) {
            cam.push(format!("f/{}", (f * 10.0).round() / 10.0));
        }
        if let Some(e) = text("exposure") {
            cam.push(format!("{e} s"));
        }
        if let Some(i) = v["iso"].as_u64() {
            cam.push(format!("ISO {i}"));
        }
        let near = text("city").or_else(|| text("state"));
        let place: Vec<String> = near.into_iter().chain(text("country")).collect();
        Facts {
            size,
            seconds: v["seconds"].as_f64().filter(|s| *s > 0.0),
            camera: (!cam.is_empty()).then(|| cam.join(" · ")),
            place: (!place.is_empty()).then(|| place.join(", ")),
        }
    }
}

/// The information about a file in its preview: Details and Device as rows
/// of a name and its words, the place, and where it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    pub details: Vec<(String, String)>,
    pub device: Vec<(String, String)>,
    pub place: Option<String>,
    pub path: String,
}

/// "1:35".
pub fn duration(seconds: f64) -> String {
    let s = seconds.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// "10 December 2026" from `2026-12-10` (anything else as it is).
pub fn long_day(t: &Texts, day: &str) -> String {
    let p: Vec<&str> = day.split('-').collect();
    match (p.as_slice(), p.get(1).and_then(|m| m.parse::<u32>().ok())) {
        ([y, _, d], Some(m @ 1..=12)) => t.fill(
            "files3.day",
            &[
                ("d", d.trim_start_matches('0')),
                ("month", &t.t(&format!("files3.month.{m}"))),
                ("y", y),
            ],
        ),
        _ => day.to_string(),
    }
}

impl Info {
    /// `kind`: the kind of the file's device.
    pub fn of(t: &Texts, f: &File, facts: &Facts, kind: Option<&str>) -> Info {
        let mut details = vec![(t.t("files3.info.kind"), t.t(f.kind_key()))];
        if f.bytes > 0 {
            details.push((t.t("files3.info.size"), size(f.bytes)));
        }
        if let Some((w, h)) = facts.size {
            let mut words = format!("{w} × {h}");
            let mp = (w * h + 500_000) / 1_000_000;
            if f.kind == FileType::Photo && mp > 0 {
                words.push_str(&format!(" · {mp} MP"));
            }
            details.push((t.t("files3.info.dimensions"), words));
        }
        if let Some(s) = facts.seconds.filter(|_| f.kind == FileType::Video) {
            details.push((t.t("files3.info.duration"), duration(s)));
        }
        if !f.day.is_empty() {
            details.push((t.t("files3.info.date"), long_day(t, &f.day)));
        }
        let mut device = Vec::new();
        if !f.device.is_empty() {
            device.push((t.t("files3.info.device"), f.device.clone()));
            let other = f.device == OTHER_FILES;
            let k = kind.map(|k| match k {
                "phone" if other => "files3.type.phone.other",
                "camera" if other => "files3.type.camera.other",
                "phone" => "files3.type.phone",
                "camera" => "files3.type.camera",
                "action" => "files3.type.action",
                _ => "files3.type.computer",
            });
            if let Some(k) = k {
                device.push((t.t("files3.info.type"), t.t(k)));
            }
        }
        if let Some(c) = &facts.camera {
            device.push((t.t("files3.info.camera"), c.clone()));
        }
        Info {
            details,
            device,
            place: facts.place.clone(),
            path: f.place(),
        }
    }
}

/// Every text key of this part (checked against en.json).
pub const KEYS: &[&str] = &[
    "files3.day",
    "files3.documents",
    "files3.info.camera",
    "files3.info.date",
    "files3.info.device",
    "files3.info.dimensions",
    "files3.info.duration",
    "files3.info.kind",
    "files3.info.size",
    "files3.info.type",
    "files3.kind.archive",
    "files3.kind.audio",
    "files3.kind.document",
    "files3.kind.heic",
    "files3.kind.jpeg",
    "files3.kind.other",
    "files3.kind.pdf",
    "files3.kind.photo",
    "files3.kind.png",
    "files3.kind.sheet",
    "files3.kind.video",
    "files3.other",
    "files3.photos",
    "files3.type.action",
    "files3.type.camera",
    "files3.type.camera.other",
    "files3.type.computer",
    "files3.type.phone",
    "files3.type.phone.other",
    "files3.videos",
];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn item(name: &str, kind: FileType) -> File {
        File::read(
            &json!({"id": "1", "name": name, "kind": kind.word(), "size_bytes": 4_200_000,
            "day": "2026-12-10", "device": "Pixel 8",
            "folder": ["Photos", "Pixel 8", "2026", "12"]}),
        )
        .unwrap()
    }

    #[test]
    fn the_information_panel() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        let facts = Facts::read(&json!({"width": 4032, "height": 3024, "camera": "Pixel 8",
            "f_number": 1.7, "exposure": "1/320", "iso": 50, "city": "Harbour",
            "country": "Northland", "seconds": null}));
        let i = Info::of(
            &t,
            &item("IMG_2041.JPG", FileType::Photo),
            &facts,
            Some("phone"),
        );
        let rows = |v: &[(String, String)]| {
            v.iter()
                .map(|(a, b)| format!("{a}: {b}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rows(&i.details),
            [
                "Kind: JPEG image",
                "Size: 4.2 MB",
                "Dimensions: 4032 × 3024 · 12 MP",
                "Date: 10 December 2026"
            ]
        );
        assert_eq!(
            rows(&i.device),
            [
                "Device: Pixel 8",
                "Type: Phone",
                "Camera: Pixel 8 · f/1.7 · 1/320 s · ISO 50"
            ]
        );
        assert_eq!(i.place.as_deref(), Some("Harbour, Northland"));
        assert_eq!(i.path, "Photos/Pixel 8/2026/12/IMG_2041.JPG");
        let mut v = item("GOPR0231.mp4", FileType::Video);
        v.device = OTHER_FILES.into();
        let i = Info::of(
            &t,
            &v,
            &Facts::read(&json!({"seconds": 95.4, "width": 3840, "height": 2160})),
            Some("phone"),
        );
        assert!(rows(&i.details).contains(&"Duration: 1:35".to_string()));
        assert!(rows(&i.details).contains(&"Dimensions: 3840 × 2160".to_string()));
        assert_eq!(
            rows(&i.device)[1],
            "Type: Phone (model not stored in the file)"
        );
        assert_eq!(i.place, None);
        assert_eq!(long_day(&t, "2026-08-02"), "2 August 2026");
        assert_eq!(long_day(&t, "No date"), "No date");
        assert_eq!(kind_key(FileType::Document, "a.pdf"), "files3.kind.pdf");
        assert_eq!(kind_key(FileType::Photo, "a.cr3"), "files3.kind.photo");
        assert_eq!(Facts::read(&json!({})), Facts::default());
    }

    #[test]
    fn every_text_exists() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in KEYS {
            assert!(t.get(k).is_some(), "{k}");
        }
        for m in 1..=12 {
            assert!(t.get(&format!("files3.month.{m}")).is_some());
        }
    }
}
