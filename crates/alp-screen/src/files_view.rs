// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 Files page (plan 0.3 S16, demo 0.28 `files`, local-model task
//! L8): a Finder-like view of the archive's own files. A side list
//! (Favorites: All files, Photos, Videos, Documents, Other; Files from
//! devices; Private: Secret folder), a tool row (Icons or List, sort, type,
//! format, search; Import and Export) and folder crumbs.
//!
//! Pure model, no GTK and no disk access: it works on a flat list of
//! [`FileItem`]s. Where the list comes from (alpd's archive listing, T73
//! to T78) and the final folder layout (plan `files-import-archive-only`,
//! DECISION 1) are still open, so the model takes each file's folder path
//! as given and builds the "Files from devices" view from the device and
//! date fields, as the demo does.
//!
//! Names come from disks anyone could have written: the screen shows them
//! as plain text only (as Advanced > Files does today).

use std::cmp::Ordering;
use std::collections::BTreeSet;

/// The virtual top folder that lists files by device, then by day.
pub const DEVICES: &str = "Files from devices";

/// What kind of file (the demo's type filter and the Favorites).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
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

    /// The kind of a file by its extension.
    pub fn of(name: &str) -> FileType {
        let ext = extension(name);
        match ext.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" | "heif" | "tif" | "tiff"
            | "dng" | "cr2" | "cr3" | "nef" | "arw" | "orf" | "raf" | "rw2" => FileType::Photo,
            "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "mts" | "m2ts" | "3gp" => {
                FileType::Video
            }
            "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "xls" | "xlsx" | "ods"
            | "csv" | "ppt" | "pptx" | "odp" | "pages" | "numbers" | "key" | "epub" => {
                FileType::Document
            }
            _ => FileType::Other,
        }
    }

    /// The Favorites folder of this kind (also the type filter's word).
    pub fn label_key(self) -> &'static str {
        match self {
            FileType::Photo => "files3.photos",
            FileType::Video => "files3.videos",
            FileType::Document => "files3.documents",
            FileType::Other => "files3.other",
        }
    }

    /// The icon colour the demo gives each kind (`COL` in demo 0.28).
    pub fn tone(self) -> &'static str {
        match self {
            FileType::Photo => "blue",
            FileType::Video => "teal",
            FileType::Document => "blue",
            FileType::Other => "violet",
        }
    }
}

/// The lower-case extension without the dot (`""` for none).
pub fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// One file in the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileItem {
    pub name: String,
    /// Its folder, `/` between parts (`Photos/Canon EOS/2026/09`).
    pub folder: String,
    pub kind: FileType,
    pub size_bytes: u64,
    /// The day it was taken or made, `YYYY-MM-DD` (empty if unknown).
    pub date: String,
    /// The phone, camera or computer it came from (empty if unknown).
    pub device: String,
}

/// Icons or a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    #[default]
    Icons,
    List,
}

/// The sort menu: name (A to Z), date (newest first), kind, size (largest
/// first). Folders always come first, by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Name,
    Date,
    Kind,
    Size,
}

impl Sort {
    pub const ALL: [Sort; 4] = [Sort::Name, Sort::Date, Sort::Kind, Sort::Size];

    pub fn label_key(self) -> &'static str {
        match self {
            Sort::Name => "files3.sort.name",
            Sort::Date => "files3.sort.date",
            Sort::Kind => "files3.sort.kind",
            Sort::Size => "files3.sort.size",
        }
    }
}

/// What the person has chosen on the page.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Query {
    /// The open folder, part by part (empty: All files).
    pub path: Vec<String>,
    /// The search words (empty: no search).
    pub search: String,
    /// The type filter (`None`: all types).
    pub kind: Option<FileType>,
    /// The format filter, an extension (`None`: all formats).
    pub format: Option<String>,
    pub sort: Sort,
    pub layout: Layout,
}

impl Query {
    /// Open a folder from the side list or the crumbs (`""`: All files).
    /// Search and filters stay; the search is cleared, as in the demo.
    pub fn open(&mut self, path: &str) {
        self.path = split(path);
        self.search.clear();
    }

    /// Open a folder shown in the current one.
    pub fn enter(&mut self, name: &str) {
        if !name.is_empty() && !name.contains('/') {
            self.path.push(name.to_string());
        }
    }
}

fn split(path: &str) -> Vec<String> {
    path.split('/')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

/// A row on the page: a folder (by name) or a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row<'a> {
    Folder(String),
    File(&'a FileItem),
}

/// A file's folder path in the view: its own, or under "Files from
/// devices" by device and day.
fn view_folder(f: &FileItem, by_device: bool) -> Vec<String> {
    if by_device {
        let device = if f.device.trim().is_empty() {
            "?"
        } else {
            f.device.trim()
        };
        let mut v = vec![DEVICES.to_string(), device.to_string()];
        if !f.date.is_empty() {
            v.push(f.date.clone());
        }
        v
    } else {
        split(&f.folder)
    }
}

fn under(folder: &[String], path: &[String]) -> bool {
    folder.len() >= path.len() && folder[..path.len()] == *path
}

/// Does the file match the search words? Every word must be found in its
/// name, kind, device or date (case does not matter); `kind_word` gives
/// the kind in the person's language.
fn matches(f: &FileItem, search: &str, kind_word: &dyn Fn(FileType) -> String) -> bool {
    let hay = format!("{} {} {} {}", f.name, kind_word(f.kind), f.device, f.date).to_lowercase();
    search
        .to_lowercase()
        .split_whitespace()
        .all(|w| hay.contains(w))
}

fn by_sort(a: &FileItem, b: &FileItem, sort: Sort) -> Ordering {
    let name = || a.name.to_lowercase().cmp(&b.name.to_lowercase());
    match sort {
        Sort::Name => name(),
        Sort::Date => b.date.cmp(&a.date).then_with(name),
        Sort::Kind => a.kind.cmp(&b.kind).then_with(name),
        Sort::Size => b.size_bytes.cmp(&a.size_bytes).then_with(name),
    }
}

/// The rows of the open folder: its sub-folders first, then its files.
/// With search words or a format chosen, every matching file under the
/// open folder is listed instead, without folders.
pub fn rows<'a>(
    files: &'a [FileItem],
    q: &Query,
    kind_word: &dyn Fn(FileType) -> String,
) -> Vec<Row<'a>> {
    let by_device = q.path.first().map(String::as_str) == Some(DEVICES);
    let flat = !q.search.trim().is_empty() || q.format.is_some();
    let mut folders = BTreeSet::new();
    let mut found: Vec<&FileItem> = Vec::new();
    for f in files {
        let folder = view_folder(f, by_device);
        if !under(&folder, &q.path) {
            continue;
        }
        if q.kind.is_some_and(|k| k != f.kind) {
            continue;
        }
        if flat {
            if q.format.as_deref().is_none_or(|x| extension(&f.name) == x)
                && matches(f, q.search.trim(), kind_word)
            {
                found.push(f);
            }
        } else if folder.len() > q.path.len() {
            folders.insert(folder[q.path.len()].clone());
        } else {
            found.push(f);
        }
    }
    found.sort_by(|a, b| by_sort(a, b, q.sort));
    let mut folders: Vec<String> = folders.into_iter().collect();
    folders.sort_by_key(|n| n.to_lowercase());
    folders
        .into_iter()
        .map(Row::Folder)
        .chain(found.into_iter().map(Row::File))
        .collect()
}

/// The format menu: every extension in the list, sorted, once.
pub fn formats(files: &[FileItem]) -> Vec<String> {
    files
        .iter()
        .map(|f| extension(&f.name))
        .filter(|e| !e.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The devices under "Files from devices", sorted, once.
pub fn devices(files: &[FileItem]) -> Vec<String> {
    files
        .iter()
        .map(|f| f.device.trim())
        .filter(|d| !d.is_empty())
        .map(str::to_string)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// One entry of the side list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// A text key (Favorites) or the device's own name.
    pub label: String,
    pub label_is_key: bool,
    /// The folder it opens (`""`: All files).
    pub path: String,
    /// Highlighted: it is the open folder.
    pub on: bool,
}

/// The side list: Favorites, then the devices, then Private holds the
/// Secret folder (always there; it asks for a password when pressed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub favorites: Vec<Place>,
    pub devices: Vec<Place>,
}

/// The Favorites folder for each kind, as the archive's top folders name
/// them today (`Photos`, `Videos`, `Documents`, `Other`).
pub fn kind_folder(k: FileType) -> &'static str {
    match k {
        FileType::Photo => "Photos",
        FileType::Video => "Videos",
        FileType::Document => "Documents",
        FileType::Other => "Other",
    }
}

pub fn side(files: &[FileItem], q: &Query) -> Side {
    let open = q.path.join("/");
    let searching = !q.search.trim().is_empty();
    let mut favorites = vec![Place {
        label: "files3.all".into(),
        label_is_key: true,
        path: String::new(),
        on: open.is_empty() && !searching,
    }];
    favorites.extend(FileType::ALL.iter().map(|k| Place {
        label: k.label_key().into(),
        label_is_key: true,
        path: kind_folder(*k).into(),
        on: open == kind_folder(*k),
    }));
    let devices = devices(files)
        .into_iter()
        .map(|d| {
            let path = format!("{DEVICES}/{d}");
            Place {
                on: open == path,
                label: d,
                label_is_key: false,
                path,
            }
        })
        .collect();
    Side { favorites, devices }
}

/// The crumbs above the rows: "Files", then each open folder with the
/// path it opens.
pub fn crumbs(q: &Query) -> Vec<(String, String)> {
    let mut v = vec![("files3.title".to_string(), String::new())];
    for i in 0..q.path.len() {
        v.push((q.path[i].clone(), q.path[..=i].join("/")));
    }
    v
}

/// Every text key this module names (checked against en.json).
pub const KEYS: &[&str] = &[
    "files3.title",
    "files3.all",
    "files3.photos",
    "files3.videos",
    "files3.documents",
    "files3.other",
    "files3.favorites",
    "files3.from_devices",
    "files3.private",
    "files3.secret",
    "files3.secret.ask",
    "files3.icons",
    "files3.list",
    "files3.sort.name",
    "files3.sort.date",
    "files3.sort.kind",
    "files3.sort.size",
    "files3.types.all",
    "files3.formats.all",
    "files3.search",
    "files3.import",
    "files3.export",
    "files3.nothing",
    "files3.note",
    "files3.search.crumb",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Texts;

    fn f(name: &str, folder: &str, size: u64, date: &str, device: &str) -> FileItem {
        FileItem {
            name: name.into(),
            folder: folder.into(),
            kind: FileType::of(name),
            size_bytes: size,
            date: date.into(),
            device: device.into(),
        }
    }

    /// The demo's FILES list (sizes in MB).
    fn demo() -> Vec<FileItem> {
        const MB: u64 = 1_000_000;
        vec![
            f("Morning.mp3", "Other/Music", 5 * MB, "2026-06-30", "Laptop"),
            f(
                "Screenshot.png",
                "Photos/Pixel/2026/12",
                MB,
                "2026-12-10",
                "Pixel",
            ),
            f(
                "IMG_2041.jpg",
                "Photos/Pixel/2026/12",
                4_200_000,
                "2026-12-10",
                "Pixel",
            ),
            f(
                "IMG_2042.jpg",
                "Photos/Pixel/2026/12",
                3_900_000,
                "2026-12-10",
                "Pixel",
            ),
            f(
                "VID_0107.mp4",
                "Videos/Pixel/2026/11",
                182 * MB,
                "2026-11-23",
                "Pixel",
            ),
            f(
                "DSC_8810.jpg",
                "Photos/Canon EOS/2026/09",
                6_800_000,
                "2026-09-14",
                "Canon EOS",
            ),
            f(
                "DSC_8811.jpg",
                "Photos/Canon EOS/2026/09",
                7_100_000,
                "2026-09-14",
                "Canon EOS",
            ),
            f(
                "DSC_8812.jpg",
                "Photos/Canon EOS/2026/09",
                6_500_000,
                "2026-09-15",
                "Canon EOS",
            ),
            f(
                "Taxes 2025.pdf",
                "Documents/Taxes",
                1_100_000,
                "2026-03-02",
                "Laptop",
            ),
            f(
                "Lease.pdf",
                "Documents/Home",
                600_000,
                "2025-08-19",
                "Laptop",
            ),
            f(
                "Budget.xlsx",
                "Documents/Home",
                200_000,
                "2026-11-01",
                "Laptop",
            ),
            f(
                "Song demo.wav",
                "Other/Music",
                38 * MB,
                "2026-06-30",
                "Laptop",
            ),
            f("old-site.zip", "Other", 240 * MB, "2024-02-11", "Laptop"),
        ]
    }

    fn word(k: FileType) -> String {
        match k {
            FileType::Photo => "Photo",
            FileType::Video => "Video",
            FileType::Document => "Document",
            FileType::Other => "Other",
        }
        .into()
    }

    fn names(r: &[Row]) -> Vec<String> {
        r.iter()
            .map(|r| match r {
                Row::Folder(n) => format!("[{n}]"),
                Row::File(f) => f.name.clone(),
            })
            .collect()
    }

    #[test]
    fn all_files_shows_the_four_kind_folders() {
        let files = demo();
        let r = rows(&files, &Query::default(), &word);
        assert_eq!(
            names(&r),
            ["[Documents]", "[Other]", "[Photos]", "[Videos]"]
        );
    }

    #[test]
    fn folders_first_then_files_in_the_chosen_order() {
        let files = demo();
        let mut q = Query::default();
        q.open("Other");
        assert_eq!(names(&rows(&files, &q, &word)), ["[Music]", "old-site.zip"]);
        q.open("Photos/Canon EOS/2026/09");
        q.sort = Sort::Size;
        assert_eq!(
            names(&rows(&files, &q, &word)),
            ["DSC_8811.jpg", "DSC_8810.jpg", "DSC_8812.jpg"]
        );
        q.sort = Sort::Date;
        assert_eq!(
            names(&rows(&files, &q, &word)),
            ["DSC_8812.jpg", "DSC_8810.jpg", "DSC_8811.jpg"]
        );
    }

    #[test]
    fn files_from_devices_sorts_by_device_then_day() {
        let files = demo();
        let mut q = Query::default();
        q.open(DEVICES);
        assert_eq!(
            names(&rows(&files, &q, &word)),
            ["[Canon EOS]", "[Laptop]", "[Pixel]"]
        );
        q.enter("Pixel");
        assert_eq!(
            names(&rows(&files, &q, &word)),
            ["[2026-11-23]", "[2026-12-10]"]
        );
        q.enter("2026-12-10");
        assert_eq!(rows(&files, &q, &word).len(), 3);
        // A name with a slash is not a folder to enter.
        q.enter("a/b");
        assert_eq!(q.path.len(), 3);
    }

    #[test]
    fn search_finds_by_name_kind_device_and_date_under_the_open_folder() {
        let files = demo();
        let mut q = Query {
            search: "canon".into(),
            ..Query::default()
        };
        assert_eq!(rows(&files, &q, &word).len(), 3);
        q.search = "  PDF  ".into();
        assert_eq!(
            names(&rows(&files, &q, &word)),
            ["Lease.pdf", "Taxes 2025.pdf"]
        );
        q.search = "laptop 2026-06".into();
        assert_eq!(
            names(&rows(&files, &q, &word)),
            ["Morning.mp3", "Song demo.wav"]
        );
        q.search = "video".into();
        assert_eq!(names(&rows(&files, &q, &word)), ["VID_0107.mp4"]);
        // Only under the open folder.
        q.path = vec!["Documents".into()];
        q.search = "laptop".into();
        assert_eq!(rows(&files, &q, &word).len(), 3);
        q.search = "nothing like this".into();
        assert!(rows(&files, &q, &word).is_empty());
        // Opening a folder ends the search.
        q.open("Photos");
        assert!(q.search.is_empty());
    }

    #[test]
    fn type_and_format_filters() {
        let files = demo();
        let q = Query {
            kind: Some(FileType::Document),
            ..Query::default()
        };
        // Folders that hold no file of that kind disappear.
        assert_eq!(names(&rows(&files, &q, &word)), ["[Documents]"]);
        let q = Query {
            format: Some("jpg".into()),
            ..Query::default()
        };
        assert_eq!(rows(&files, &q, &word).len(), 5);
        assert_eq!(
            formats(&files),
            ["jpg", "mp3", "mp4", "pdf", "png", "wav", "xlsx", "zip"]
        );
    }

    #[test]
    fn kinds_by_extension() {
        assert_eq!(FileType::of("a.JPG"), FileType::Photo);
        assert_eq!(FileType::of("b.heic"), FileType::Photo);
        assert_eq!(FileType::of("c.MOV"), FileType::Video);
        assert_eq!(FileType::of("d.pdf"), FileType::Document);
        assert_eq!(FileType::of("e.mp3"), FileType::Other);
        assert_eq!(FileType::of(".hidden"), FileType::Other);
        assert_eq!(FileType::of("no-extension"), FileType::Other);
        assert_eq!(extension(".bashrc"), "");
        assert_eq!(extension("x."), "");
    }

    #[test]
    fn side_list_and_crumbs() {
        let files = demo();
        let mut q = Query::default();
        let s = side(&files, &q);
        assert!(s.favorites[0].on);
        assert_eq!(s.favorites.len(), 5);
        assert_eq!(
            s.devices
                .iter()
                .map(|p| p.label.as_str())
                .collect::<Vec<_>>(),
            ["Canon EOS", "Laptop", "Pixel"]
        );
        q.open("Files from devices/Pixel");
        let s = side(&files, &q);
        assert!(!s.favorites[0].on);
        assert!(s.devices[2].on);
        assert_eq!(
            crumbs(&q),
            [
                ("files3.title".to_string(), String::new()),
                (DEVICES.to_string(), DEVICES.to_string()),
                ("Pixel".to_string(), format!("{DEVICES}/Pixel")),
            ]
        );
    }

    #[test]
    fn an_empty_archive_shows_nothing_and_no_devices() {
        let q = Query::default();
        assert!(rows(&[], &q, &word).is_empty());
        assert!(side(&[], &q).devices.is_empty());
        assert!(formats(&[]).is_empty());
    }

    #[test]
    fn every_key_exists_in_the_english_texts() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in KEYS {
            assert!(t.get(k).is_some(), "missing text {k}");
        }
    }
}
