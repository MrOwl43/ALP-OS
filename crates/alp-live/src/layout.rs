// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where a file goes inside the archive (ADR 0051, owner DECISION 1 of
//! `docs/plans/files-import-archive-only.md`, decided 2026-12-22).
//!
//! The owner's rule: folders are sorted **by source first, then by date**.
//! A physical import (USB disk, memory card, camera or phone by cable) and
//! random files dropped into the Inbox are sorted **by device, then year and
//! month**, with a **day** level only when a month folder would hold more
//! than 100 files.
//!
//! ```text
//! Inbox/                                         drop anything; the sorter empties it
//! Phones/<device>/<YYYY>/<YYYY-MM>/              phone backup (device name from pairing)
//! Cameras/<make model>/<YYYY>/<YYYY-MM>/[<YYYY-MM-DD>/]
//! Cameras/Other photos/<YYYY>/<YYYY-MM>/[<YYYY-MM-DD>/]
//! Other files/<device>/<YYYY>/<YYYY-MM>/[<YYYY-MM-DD>/]
//! My folders/                                    the person's own; never re-sorted
//! Computers/<name>/                              reserved for computer backup
//! ```
//!
//! Pure: no disk access, no clock, no metadata reading. The caller reads
//! the capture date with the pinned metadata tool, converts every date to
//! the server's time zone, and tells [`plan`] what the month folders it
//! will touch already hold ([`MonthState`]). The plan never moves a file
//! that is already in the archive: the photo service treats a moved file
//! as a new one and loses its albums, so a month folder that crosses 100
//! files keeps its loose files and only new files go into day folders
//! ([`Plan::mixed`] lists those folders for a later, confirmed tidy-up).
//!
//! Folder names are stable English words; the screen translates them.
//! Device and camera names come from metadata anyone could have written,
//! so [`clean_name`] makes them safe as one folder name.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const INBOX: &str = "Inbox";
pub const PHONES: &str = "Phones";
pub const CAMERAS: &str = "Cameras";
pub const OTHER_FILES: &str = "Other files";
pub const MY_FOLDERS: &str = "My folders";
pub const COMPUTERS: &str = "Computers";

/// Every top folder, in the order the Files side list shows them.
pub const TOP_FOLDERS: [&str; 6] = [INBOX, PHONES, CAMERAS, OTHER_FILES, MY_FOLDERS, COMPUTERS];

/// Photos and videos with no camera in their metadata. The Files page shows
/// them in Other files, with those of the gallery (owner, 2026-12-28).
pub const UNKNOWN_CAMERA: &str = "Other photos";
/// Its name until 0.3.6. Nothing in the archive moves, so it is still there.
pub const UNKNOWN_CAMERA_BEFORE: &str = "Unknown camera";
/// Other files whose device is not known (a drop into the Inbox).
pub const UNKNOWN_DEVICE: &str = "Unknown device";

/// A month folder gets day folders when it would hold more than this many
/// files (owner, 2026-12-22: "day only if there are over 100 files").
pub const DAY_SPLIT_OVER: usize = 100;

/// The Files page's folder for what was imported (demo 0.28).
pub const IMPORTED: &str = "Imported";

/// A folder of an import as the Files page shows it, by device, year and
/// month (demo 0.28): `Cameras/Canon EOS/2026/2026-12/2026-12-10` is
/// `Imported/Canon EOS/2026/12`. `None` for any other folder.
pub fn shown(folder: &Path) -> Option<PathBuf> {
    let mut c = folder.iter().map(|c| c.to_str());
    let top = c.next()??;
    if ![CAMERAS, OTHER_FILES].contains(&top) {
        return None;
    }
    let (device, year, month) = (c.next()??, c.next()??, c.next()??);
    let month = month.strip_prefix(year)?.strip_prefix('-')?;
    if year.len() != 4 || month.len() != 2 {
        return None;
    }
    Day::new(year.parse().ok()?, month.parse().ok()?, 1)?;
    let device = if no_camera(device) {
        OTHER_FILES
    } else {
        device
    };
    Some([IMPORTED, device, year, month].iter().collect())
}

/// Is this the folder of photos that name no camera?
pub fn no_camera(folder: &str) -> bool {
    [UNKNOWN_CAMERA, UNKNOWN_CAMERA_BEFORE].contains(&folder)
}

/// Longest device or camera folder name, in characters.
pub const NAME_MAX_CHARS: usize = 64;
/// The longest file name that Linux and gocryptfs take.
pub const FILE_MAX_BYTES: usize = 255;

/// A calendar day in the server's time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day {
    year: u16,
    month: u8,
    day: u8,
}

/// Capture dates outside these years are treated as missing: cameras with
/// a lost clock write 0000 or 1970 (the Unix start a reset clock falls
/// back to), and some write nonsense.
const FIRST_YEAR: u16 = 1971;
const LAST_YEAR: u16 = 2099;
/// The day of a file with no date of its own: no camera's, for a disk has no
/// file date before 1980 (FAT). Files shows it as "No date".
pub const NO_DAY: Day = Day {
    year: FIRST_YEAR,
    month: 1,
    day: 1,
};

impl Day {
    /// A real calendar day, or `None` (no 31 April, 29 February only in
    /// leap years, years 1971 to 2099).
    pub fn new(year: u16, month: u8, day: u8) -> Option<Day> {
        if !(FIRST_YEAR..=LAST_YEAR).contains(&year) || !(1..=12).contains(&month) || day == 0 {
            return None;
        }
        let leap =
            (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
        let last = match month {
            2 if leap => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        (day <= last).then_some(Day { year, month, day })
    }

    /// The date part of a metadata date as ExifTool prints it
    /// (`2023:08:14 10:22:01`, also `2023-08-14T10:22:01+02:00`). Only the
    /// day is read; the caller converts to the server's time zone first
    /// when the value carries an offset.
    pub fn parse(text: &str) -> Option<Day> {
        let text = text.trim();
        let b = text.as_bytes();
        if b.len() < 10 || !matches!(b[4], b':' | b'-') || b[7] != b[4] {
            return None;
        }
        let num = |range: std::ops::Range<usize>| -> Option<u16> {
            let part = text.get(range)?;
            if part.bytes().all(|c| c.is_ascii_digit()) {
                part.parse().ok()
            } else {
                None
            }
        };
        if b.len() > 10 && !matches!(b[10], b' ' | b'T') {
            return None;
        }
        let year = num(0..4)?;
        let month = u8::try_from(num(5..7)?).ok()?;
        let day = u8::try_from(num(8..10)?).ok()?;
        Day::new(year, month, day)
    }

    pub fn year(self) -> u16 {
        self.year
    }

    pub fn month(self) -> u8 {
        self.month
    }

    pub fn day(self) -> u8 {
        self.day
    }

    /// `2023`
    pub fn year_folder(self) -> String {
        format!("{:04}", self.year)
    }

    /// `2023-08`
    pub fn month_folder(self) -> String {
        format!("{:04}-{:02}", self.year, self.month)
    }

    /// `2023-08-14`
    pub fn day_folder(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

/// Where a batch of files comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Phone backup through the app; the device name given at pairing.
    /// Sorted by source, then year and month (no day level: the owner's
    /// day rule is for imports and random files).
    Phone { device: String },
    /// A physical import: USB disk or stick, memory card, old computer
    /// disk, camera or phone by cable. `from` is that device's name (the
    /// disk's label, the camera's name); it names the folder of files
    /// that have no camera of their own in their metadata.
    Import { from: String, by_cable_camera: bool },
    /// Random files dropped into the Inbox.
    Inbox,
}

/// What kind of file, by its extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Photo,
    Video,
    /// `.xmp`, `.aae` and the like: follow the photo they describe.
    Sidecar,
    Other,
}

impl Kind {
    pub fn of(name: &str) -> Kind {
        let ext = Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        // What the gallery shows (its list of endings) and what cameras
        // write besides: those are kept and seen on the Files page. Left
        // out, and counted by an import: endings that mostly mean something
        // else (.cap, .cin, .svg) and preview copies (.lrv).
        // .ts, .mod and .dv are videos only by name here: an import looks
        // inside before it takes one.
        match ext.as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" | "png" | "gif" | "webp" | "bmp" | "heic" | "heif"
            | "hif" | "avif" | "jxl" | "jp2" | "insp" | "mpo" | "psd" | "tif" | "tiff" | "dng"
            | "cr2" | "cr3" | "crw" | "nef" | "nrw" | "arw" | "srf" | "sr2" | "orf" | "ori"
            | "raf" | "raw" | "rw2" | "rwl" | "pef" | "srw" | "x3f" | "3fr" | "fff" | "iiq"
            | "ari" | "dcr" | "erf" | "k25" | "kdc" | "mrw" | "mef" | "mos" | "gpr" => Kind::Photo,
            "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "mts" | "m2ts" | "m2t" | "3gp"
            | "3gpp" | "3g2" | "mpg" | "mpeg" | "mpe" | "vob" | "wmv" | "asf" | "flv" | "mxf"
            | "insv" | "360" | "braw" | "r3d" | "crm" | "tod" | "ts" | "mod" | "dv" => Kind::Video,
            "xmp" | "aae" | "thm" => Kind::Sidecar,
            _ => Kind::Other,
        }
    }

    pub(crate) fn is_media(self) -> bool {
        matches!(self, Kind::Photo | Kind::Video)
    }
}

/// What the caller knows about one file to be placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFacts {
    /// Where the file is now (on the source device or in the Inbox). Only
    /// its folder and name are used, to keep pairs together.
    pub path: PathBuf,
    /// Capture date from the metadata, already in the server's time zone.
    pub taken: Option<Day>,
    /// The file's own modified date, in the server's time zone.
    pub modified: Day,
    /// Camera make and model from the metadata (`Make`, `Model`).
    pub make: Option<String>,
    pub model: Option<String>,
}

/// What a month folder already holds (the caller reads this before the plan).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MonthState {
    /// Files directly in the month folder (not in day folders).
    pub loose_files: usize,
    /// The month folder already has day folders.
    pub has_day_folders: bool,
}

/// Where one file goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    /// The file, as given.
    pub path: PathBuf,
    /// The folder it goes into, relative to the archive's top folder.
    pub folder: PathBuf,
    /// The day used for the folders.
    pub day: Day,
    /// No usable capture date: the file's own date was used, and Files can
    /// filter on "date not certain".
    pub date_certain: bool,
}

/// The result of [`plan`], in the order the files were given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub placements: Vec<Placement>,
    /// Month folders that now hold both loose files (left in place, never
    /// moved by the sorter) and day folders.
    pub mixed: Vec<PathBuf>,
}

/// The month folders a batch would use, before any day level. The caller
/// reads a [`MonthState`] for each and passes them to [`plan`].
pub fn month_folders(source: &Source, files: &[FileFacts]) -> BTreeSet<PathBuf> {
    resolve(source, files)
        .into_iter()
        .map(|r| r.month_folder)
        .collect()
}

/// Places a batch of files from one source.
///
/// Pairs stay together: files in the same source folder with the same name
/// before the extension (RAW + JPEG, Live Photo HEIC + MOV, `.xmp`, `.aae`)
/// all go where the group's lead goes; the lead is the first photo or video
/// with a capture date, else the first photo or video, else the first file.
///
/// A month folder gets day folders when it already has them, or when its
/// loose files plus the batch's files for that month are more than
/// [`DAY_SPLIT_OVER`]. Phone backups never get day folders.
pub fn plan(source: &Source, files: &[FileFacts], months: &BTreeMap<PathBuf, MonthState>) -> Plan {
    let resolved = resolve(source, files);
    let day_rule = !matches!(source, Source::Phone { .. });

    let mut incoming: BTreeMap<&Path, usize> = BTreeMap::new();
    for r in &resolved {
        *incoming.entry(r.month_folder.as_path()).or_default() += 1;
    }
    let mut split: BTreeSet<&Path> = BTreeSet::new();
    let mut mixed = Vec::new();
    for (folder, count) in &incoming {
        let state = months.get(*folder).copied().unwrap_or_default();
        if day_rule
            && (state.has_day_folders || state.loose_files.saturating_add(*count) > DAY_SPLIT_OVER)
        {
            split.insert(folder);
            if state.loose_files > 0 {
                mixed.push(folder.to_path_buf());
            }
        }
    }

    let placements = files
        .iter()
        .zip(&resolved)
        .map(|(f, r)| {
            let folder = if split.contains(r.month_folder.as_path()) {
                r.month_folder.join(r.day.day_folder())
            } else {
                r.month_folder.clone()
            };
            Placement {
                path: f.path.clone(),
                folder,
                day: r.day,
                date_certain: r.date_certain,
            }
        })
        .collect();
    Plan { placements, mixed }
}

/// One file's day and month folder, after pairs are grouped.
struct Resolved {
    day: Day,
    date_certain: bool,
    month_folder: PathBuf,
}

fn resolve(source: &Source, files: &[FileFacts]) -> Vec<Resolved> {
    // Group by (source folder, name before the extension, lowercased).
    let mut groups: BTreeMap<(PathBuf, Vec<u8>), Vec<usize>> = BTreeMap::new();
    for (i, f) in files.iter().enumerate() {
        groups.entry(pair_key(&f.path)).or_default().push(i);
    }
    let mut lead_of = vec![0usize; files.len()];
    for members in groups.values() {
        let kind = |i: usize| Kind::of(&name_of(&files[i].path));
        let lead = members
            .iter()
            .copied()
            .find(|&i| kind(i).is_media() && files[i].taken.is_some())
            .or_else(|| members.iter().copied().find(|&i| kind(i).is_media()))
            .unwrap_or(members[0]);
        for &i in members {
            lead_of[i] = lead;
        }
    }
    lead_of
        .iter()
        .map(|&lead| {
            let f = &files[lead];
            let (day, date_certain) = match f.taken {
                Some(day) => (day, true),
                None => (f.modified, false),
            };
            let base = device_folder(source, f);
            let month_folder = base.join(day.year_folder()).join(day.month_folder());
            Resolved {
                day,
                date_certain,
                month_folder,
            }
        })
        .collect()
}

/// The folder above the year folders for this file (its lead, for pairs).
fn device_folder(source: &Source, f: &FileFacts) -> PathBuf {
    let kind = Kind::of(&name_of(&f.path));
    match source {
        Source::Phone { device } => Path::new(PHONES).join(clean_name(device, "Phone")),
        Source::Import { .. } | Source::Inbox if kind.is_media() || kind == Kind::Sidecar => {
            let camera = camera_name(f.make.as_deref(), f.model.as_deref());
            let camera = match (camera, source) {
                (Some(c), _) => c,
                (
                    None,
                    Source::Import {
                        from,
                        by_cable_camera: true,
                    },
                ) => clean_name(from, UNKNOWN_CAMERA),
                (None, _) => UNKNOWN_CAMERA.to_string(),
            };
            Path::new(CAMERAS).join(camera)
        }
        Source::Import { from, .. } => {
            Path::new(OTHER_FILES).join(clean_name(from, UNKNOWN_DEVICE))
        }
        Source::Inbox => Path::new(OTHER_FILES).join(UNKNOWN_DEVICE),
    }
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn pair_key(path: &Path) -> (PathBuf, Vec<u8>) {
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = path.file_name().unwrap_or_default();
    // Two names that are no text must not look the same.
    let key = match name.to_str() {
        Some(n) => lead(n).to_lowercase().into_bytes(),
        None => std::os::unix::ffi::OsStrExt::as_bytes(name).to_vec(),
    };
    (dir, key)
}

/// The part of a name that a pair shares: without its extension, and
/// without those before it that are a photo's or a sidecar's too ("IMG_1" of
/// "IMG_1.CR2.xmp"). Other dots are the person's: "2024.05.01 party.jpg" is
/// no pair with "2024.06.02 sea.jpg".
pub(crate) fn lead(name: &str) -> &str {
    let mut n = name;
    while let Some(at) = n.rfind('.').filter(|at| *at > 0) {
        if n.len() < name.len() && Kind::of(n) == Kind::Other && !of_a_camera(&n[at + 1..]) {
            break;
        }
        n = &n[..at];
    }
    n
}

/// What phones put between the name and the extension: "PXL_1.RAW-01.COVER.jpg"
/// and "PXL_1.RAW-02.ORIGINAL.dng" are one photo, like "PXL_1.MP.jpg" and
/// "PXL_1.MP".
fn of_a_camera(part: &str) -> bool {
    let word = match part.rsplit_once('-') {
        Some((w, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => w,
        _ => part,
    };
    [
        "RAW",
        "COVER",
        "ORIGINAL",
        "MP",
        "MOTION",
        "PORTRAIT",
        "NIGHT",
        "MAIN",
        "TS",
        "LS",
        "LONG_EXPOSURE",
        "PANO",
        "VB",
    ]
    .contains(&word)
}

/// Company words cameras put after the brand (`NIKON CORPORATION`).
const MAKE_SUFFIXES: [&str; 8] = [
    " corporation",
    " corp.",
    " corp",
    " imaging",
    " co., ltd.",
    " co.,ltd.",
    " company",
    ", inc.",
];

/// The camera folder name from metadata: "Canon EOS R6", "Apple iPhone 13",
/// "NIKON D750". `None` when neither field holds a usable name.
pub fn camera_name(make: Option<&str>, model: Option<&str>) -> Option<String> {
    let mut make = make.map(str::trim).unwrap_or("").to_string();
    loop {
        let lower = make.to_lowercase();
        match MAKE_SUFFIXES.iter().find(|s| lower.ends_with(*s)) {
            Some(s) => {
                let keep = make.len() - s.len();
                make.truncate(keep);
                make = make.trim_end().to_string();
            }
            None => break,
        }
    }
    let model = model.map(str::trim).unwrap_or("");
    // "Canon" + "Canon EOS R6" is "Canon EOS R6", not "Canon Canon EOS R6".
    let joined = if make.is_empty() || model.to_lowercase().starts_with(&make.to_lowercase()) {
        model.to_string()
    } else if model.is_empty() {
        make
    } else {
        format!("{make} {model}")
    };
    let cleaned = clean_name(&joined, "");
    (!cleaned.is_empty()).then_some(cleaned)
}

/// One safe folder name from text anyone could have written: no `/`, `\`,
/// control characters or characters Windows and macOS refuse, spaces
/// collapsed, no leading or trailing dots or spaces, no `.` or `..`, at
/// most [`NAME_MAX_CHARS`] characters. Empty after cleaning: `fallback`.
pub fn clean_name(text: &str, fallback: &str) -> String {
    // Dots in front go before the cut: 64 of them would leave no name.
    let mut short: String = clean(text)
        .trim_start_matches(['.', ' '])
        .chars()
        .take(NAME_MAX_CHARS)
        .collect();
    // 64 letters can be 256 bytes, one more than a disk takes.
    short.truncate(short.floor_char_boundary(FILE_MAX_BYTES));
    not_empty(&short, fallback)
}

/// [`clean_name`] for a file: as long as a disk can take it
/// ([`FILE_MAX_BYTES`]), and it keeps its extension.
pub fn clean_file(text: &str, fallback: &str) -> String {
    let name = not_empty(&clean(text), fallback);
    if name.len() <= FILE_MAX_BYTES {
        return name;
    }
    match name.rsplit_once('.').filter(|(_, x)| x.len() <= 20) {
        Some((stem, x)) => fit(stem, &format!(".{x}")),
        None => fit(&name, ""),
    }
}

/// `name` with number `n` before its extensions; 1 is the name itself. A
/// name that would be too long for a disk loses letters before the number,
/// never its extension. `at`: where its extensions begin.
pub(crate) fn with_number(name: &str, n: u32, at: usize) -> String {
    if n == 1 {
        return clean_length(name);
    }
    let tail = format!(" ({n}){}", name.get(at..).unwrap_or_default());
    if tail.len() < FILE_MAX_BYTES {
        return fit(name.get(..at).unwrap_or(name), &tail);
    }
    match name.rsplit_once('.').filter(|(_, x)| x.len() <= 20) {
        Some((stem, x)) => fit(stem, &format!(" ({n}).{x}")),
        None => fit(name, &format!(" ({n})")),
    }
}

fn clean_length(name: &str) -> String {
    if name.len() <= FILE_MAX_BYTES {
        name.into()
    } else {
        clean_file(name, "file")
    }
}

/// `stem` and `tail` as one file name, `stem` cut where a disk cannot take
/// it.
fn fit(stem: &str, tail: &str) -> String {
    let mut end = stem.len().min(FILE_MAX_BYTES.saturating_sub(tail.len()));
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{tail}", &stem[..end])
}

fn clean(text: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in text.chars() {
        let c = if c.is_control()
            || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        {
            ' '
        } else {
            c
        };
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    out
}

fn not_empty(name: &str, fallback: &str) -> String {
    match name.trim_matches(|c: char| c == '.' || c == ' ') {
        "" => fallback.to_string(),
        n => n.to_string(),
    }
}

/// A free file name in a folder: the name as it is, or with " (2)", " (3)"
/// and so on before the extension ("IMG_0001 (2).JPG"). Pairs should be
/// given one number together; this function only answers for one name.
pub fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    let (stem, ext) = match name
        .char_indices()
        .skip(1)
        .filter(|&(_, c)| c == '.')
        .last()
    {
        Some((i, _)) => (&name[..i], &name[i..]),
        None => (name, ""),
    };
    (2u32..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_pair_shares() {
        for (n, l) in [
            ("IMG_1.CR2.xmp", "IMG_1"),
            ("IMG_1.HEIC", "IMG_1"),
            ("2024.05.01 party.jpg", "2024.05.01 party"),
            ("trip.day1.CR2.xmp", "trip.day1"),
            ("PXL_1.RAW-01.COVER.jpg", "PXL_1"),
            ("PXL_1.RAW-02.ORIGINAL.dng", "PXL_1"),
            ("PXL_1.MP.jpg", "PXL_1"),
            ("PXL_1.MP", "PXL_1"),
            ("sea.cover.jpg", "sea.cover"),
            (".hidden.jpg", ".hidden"),
            (".jpg", ".jpg"),
            ("no dot", "no dot"),
        ] {
            assert_eq!(lead(n), l, "{n}");
        }
        assert!(clean_name(&"\u{1F600}".repeat(80), "x").len() <= FILE_MAX_BYTES);
    }

    fn d(y: u16, m: u8, day: u8) -> Day {
        Day::new(y, m, day).unwrap()
    }

    fn photo(path: &str, taken: Option<Day>, make: &str, model: &str) -> FileFacts {
        FileFacts {
            path: PathBuf::from(path),
            taken,
            modified: d(2024, 1, 5),
            make: (!make.is_empty()).then(|| make.to_string()),
            model: (!model.is_empty()).then(|| model.to_string()),
        }
    }

    fn card() -> Source {
        Source::Import {
            from: "HOLIDAY".into(),
            by_cable_camera: false,
        }
    }

    fn folders(p: &Plan) -> Vec<String> {
        p.placements
            .iter()
            .map(|x| x.folder.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn an_import_as_the_files_page_shows_it() {
        let s = |f: &str| shown(Path::new(f)).map(|p| p.to_string_lossy().into_owned());
        let want = Some("Imported/Canon EOS/2026/12".to_string());
        assert_eq!(s("Cameras/Canon EOS/2026/2026-12"), want);
        assert_eq!(s("Cameras/Canon EOS/2026/2026-12/2026-12-10"), want);
        assert_eq!(s("Phones/Pixel/2026/2026-12"), None);
        assert_eq!(s("Cameras/Canon EOS/2026"), None);
    }

    #[test]
    fn days_are_real_calendar_days() {
        assert!(Day::new(2024, 2, 29).is_some());
        assert!(Day::new(2023, 2, 29).is_none());
        assert!(Day::new(1900, 2, 29).is_none());
        assert!(Day::new(2000, 2, 29).is_some());
        assert!(Day::new(2023, 4, 31).is_none());
        assert!(Day::new(2023, 13, 1).is_none());
        assert!(Day::new(2023, 1, 0).is_none());
        assert!(Day::new(1970, 1, 1).is_none());
        assert!(Day::new(2100, 1, 1).is_none());
    }

    #[test]
    fn metadata_dates_parse() {
        assert_eq!(Day::parse("2023:08:14 10:22:01"), Some(d(2023, 8, 14)));
        assert_eq!(
            Day::parse("2023-08-14T10:22:01+02:00"),
            Some(d(2023, 8, 14))
        );
        assert_eq!(Day::parse(" 2023:08:14 "), Some(d(2023, 8, 14)));
        for bad in [
            "0000:00:00 00:00:00",
            "1970:01:01 00:00:00",
            "2023:8:14",
            "2023:08-14",
            "2023:08:14X",
            "abcd:ef:gh",
            "",
            "2023:02:30",
        ] {
            assert_eq!(Day::parse(bad), None, "{bad}");
        }
        assert_eq!(d(2023, 8, 4).day_folder(), "2023-08-04");
        assert_eq!(d(2023, 8, 4).month_folder(), "2023-08");
    }

    #[test]
    fn kinds_by_extension() {
        assert_eq!(Kind::of("a.CR2"), Kind::Photo);
        assert_eq!(Kind::of("a.heic"), Kind::Photo);
        assert_eq!(Kind::of("a.MOV"), Kind::Video);
        assert_eq!(Kind::of("a.CR2.xmp"), Kind::Sidecar);
        assert_eq!(Kind::of("a.pdf"), Kind::Other);
        assert_eq!(Kind::of("README"), Kind::Other);
        for n in ["a.HIF", "a.jxl", "a.raw", "a.psd", "a.gpr"] {
            assert_eq!(Kind::of(n), Kind::Photo, "{n}");
        }
        for n in ["a.insv", "a.3g2", "a.mxf", "a.tod", "a.ts"] {
            assert_eq!(Kind::of(n), Kind::Video, "{n}");
        }
    }

    #[test]
    fn camera_names_are_cleaned() {
        let cases = [
            (Some("Canon"), Some("Canon EOS R6"), Some("Canon EOS R6")),
            (
                Some("NIKON CORPORATION"),
                Some("NIKON D750"),
                Some("NIKON D750"),
            ),
            (
                Some("OLYMPUS IMAGING CORP."),
                Some("E-M10"),
                Some("OLYMPUS E-M10"),
            ),
            (Some("Apple"), Some("iPhone 13"), Some("Apple iPhone 13")),
            (Some("SONY"), None, Some("SONY")),
            (None, Some("DMC-GX80"), Some("DMC-GX80")),
            (Some("  "), Some(" "), None),
            (None, None, None),
            (Some("Evil"), Some("../../etc"), Some("Evil .. .. etc")),
        ];
        for (make, model, want) in cases {
            assert_eq!(
                camera_name(make, model).as_deref(),
                want,
                "{make:?} {model:?}"
            );
        }
    }

    #[test]
    fn names_are_safe_folder_names() {
        assert_eq!(clean_name("a/b\\c", "x"), "a b c");
        assert_eq!(clean_name("..", "x"), "x");
        assert_eq!(clean_name(" .hidden. ", "x"), "hidden");
        assert_eq!(clean_name("tab\there\nnew", "x"), "tab here new");
        assert_eq!(clean_name("a:b*c?d\"e<f>g|h", "x"), "a b c d e f g h");
        assert_eq!(clean_name("", "fallback"), "fallback");
        assert_eq!(clean_name("εινφζπ Βν σβΓα", "x"), "εινφζπ Βν σβΓα");
        let long = "é".repeat(200);
        assert_eq!(clean_name(&long, "x").chars().count(), NAME_MAX_CHARS);
    }

    #[test]
    fn a_long_file_name_keeps_its_extension() {
        let shot = "Screenshot_20240105-101010_com.example.a.very.long.name.of.an.app.jpg";
        assert_eq!(clean_file(shot, "x"), shot);
        assert_eq!(clean_file("a/b:c.jpg", "x"), "a b c.jpg");
        assert_eq!(clean_file("..", "x"), "x");
        let long = format!("{}.jpg", "Β".repeat(200));
        let short = clean_file(&long, "x");
        assert!(short.ends_with("Β.jpg") && short.len() <= FILE_MAX_BYTES);

        // The longest there is, with a number: every number a name of its own.
        let name = format!("{}.CR2.xmp", "x".repeat(247));
        assert_eq!(with_number(&name, 1, 247), name);
        let (two, ten) = (with_number(&name, 2, 247), with_number(&name, 10, 247));
        assert!(two.ends_with("x (2).CR2.xmp") && two.len() == FILE_MAX_BYTES);
        assert!(ten.ends_with("x (10).CR2.xmp") && ten.len() == FILE_MAX_BYTES);
        // All of it extensions.
        let odd = format!("a.{}.jpg", "y".repeat(249));
        let two = with_number(&odd, 2, 1);
        assert!(two.ends_with("y (2).jpg") && two.len() <= FILE_MAX_BYTES);
    }

    #[test]
    fn camera_photos_go_by_camera_then_year_and_month() {
        let files = [
            photo(
                "/m/DCIM/IMG_1.JPG",
                Some(d(2023, 8, 14)),
                "Canon",
                "Canon EOS R6",
            ),
            photo(
                "/m/DCIM/DSC_2.NEF",
                Some(d(2019, 1, 2)),
                "NIKON CORPORATION",
                "NIKON D750",
            ),
        ];
        let p = plan(&card(), &files, &BTreeMap::new());
        assert_eq!(
            folders(&p),
            [
                "Cameras/Canon EOS R6/2023/2023-08",
                "Cameras/NIKON D750/2019/2019-01"
            ]
        );
        assert!(p.placements.iter().all(|x| x.date_certain));
        assert!(p.mixed.is_empty());
    }

    #[test]
    fn missing_capture_date_uses_the_file_date_and_says_so() {
        let files = [photo("/m/a.jpg", None, "", "")];
        let p = plan(&card(), &files, &BTreeMap::new());
        assert_eq!(folders(&p), ["Cameras/Other photos/2024/2024-01"]);
        assert!(!p.placements[0].date_certain);
        assert_eq!(p.placements[0].day, d(2024, 1, 5));
    }

    #[test]
    fn camera_by_cable_names_photos_without_metadata() {
        let src = Source::Import {
            from: "GoPro HERO9".into(),
            by_cable_camera: true,
        };
        let p = plan(
            &src,
            &[photo("/c/GX01.MP4", None, "", "")],
            &BTreeMap::new(),
        );
        assert_eq!(folders(&p), ["Cameras/GoPro HERO9/2024/2024-01"]);
    }

    #[test]
    fn other_files_go_by_device_then_date() {
        let doc = photo("/m/docs/tax.pdf", None, "", "");
        let p = plan(&card(), std::slice::from_ref(&doc), &BTreeMap::new());
        assert_eq!(folders(&p), ["Other files/HOLIDAY/2024/2024-01"]);
        let p = plan(&Source::Inbox, &[doc], &BTreeMap::new());
        assert_eq!(folders(&p), ["Other files/Unknown device/2024/2024-01"]);
    }

    #[test]
    fn phone_backup_goes_by_device_then_year_and_month_without_days() {
        let src = Source::Phone {
            device: "Bill's Pixel".into(),
        };
        let files: Vec<_> = (0..250)
            .map(|i| {
                photo(
                    &format!("/u/IMG_{i}.jpg"),
                    Some(d(2025, 3, 1)),
                    "Google",
                    "Pixel 8",
                )
            })
            .collect();
        let p = plan(&src, &files, &BTreeMap::new());
        assert!(
            folders(&p)
                .iter()
                .all(|f| f == "Phones/Bill's Pixel/2025/2025-03")
        );
        assert!(p.mixed.is_empty());
    }

    fn many(n: usize, day_of: impl Fn(usize) -> u8) -> Vec<FileFacts> {
        (0..n)
            .map(|i| {
                photo(
                    &format!("/m/IMG_{i:04}.JPG"),
                    Some(d(2023, 8, day_of(i))),
                    "Canon",
                    "EOS R6",
                )
            })
            .collect()
    }

    #[test]
    fn exactly_100_files_stay_in_the_month_folder() {
        let p = plan(
            &card(),
            &many(100, |i| 1 + (i % 28) as u8),
            &BTreeMap::new(),
        );
        assert!(
            folders(&p)
                .iter()
                .all(|f| f == "Cameras/Canon EOS R6/2023/2023-08")
        );
    }

    #[test]
    fn more_than_100_files_get_day_folders() {
        let p = plan(
            &card(),
            &many(101, |i| if i < 60 { 14 } else { 15 }),
            &BTreeMap::new(),
        );
        let f = folders(&p);
        assert_eq!(f[0], "Cameras/Canon EOS R6/2023/2023-08/2023-08-14");
        assert_eq!(f[100], "Cameras/Canon EOS R6/2023/2023-08/2023-08-15");
        assert_eq!(f.iter().filter(|x| x.ends_with("2023-08-14")).count(), 60);
        assert!(p.mixed.is_empty());
    }

    #[test]
    fn the_count_is_per_month_folder() {
        // 80 in August and 80 in September: neither month is over 100.
        let mut files = many(80, |_| 3);
        files.extend((0..80).map(|i| {
            photo(
                &format!("/m/S_{i}.JPG"),
                Some(d(2023, 9, 3)),
                "Canon",
                "EOS R6",
            )
        }));
        let p = plan(&card(), &files, &BTreeMap::new());
        assert!(folders(&p).iter().all(|f| !f.ends_with("-03")));
    }

    #[test]
    fn existing_files_count_and_are_never_moved() {
        let month = PathBuf::from("Cameras/Canon EOS R6/2023/2023-08");
        let mut months = BTreeMap::new();
        months.insert(
            month.clone(),
            MonthState {
                loose_files: 95,
                has_day_folders: false,
            },
        );
        // 95 already there + 5 new = 100: still the month folder.
        let p = plan(&card(), &many(5, |_| 20), &months);
        assert!(
            folders(&p)
                .iter()
                .all(|f| f == "Cameras/Canon EOS R6/2023/2023-08")
        );
        // 95 + 6 = 101: new files go to day folders, the 95 stay where they are.
        let p = plan(&card(), &many(6, |_| 20), &months);
        assert!(
            folders(&p)
                .iter()
                .all(|f| f.ends_with("2023-08/2023-08-20"))
        );
        assert_eq!(p.mixed, [month]);
    }

    #[test]
    fn a_month_with_day_folders_keeps_using_them() {
        let month = PathBuf::from("Cameras/Canon EOS R6/2023/2023-08");
        let mut months = BTreeMap::new();
        months.insert(
            month,
            MonthState {
                loose_files: 0,
                has_day_folders: true,
            },
        );
        let p = plan(&card(), &many(1, |_| 9), &months);
        assert_eq!(
            folders(&p),
            ["Cameras/Canon EOS R6/2023/2023-08/2023-08-09"]
        );
        assert!(p.mixed.is_empty());
    }

    #[test]
    fn pairs_and_sidecars_stay_together() {
        let files = [
            photo(
                "/m/DCIM/IMG_0001.CR2",
                Some(d(2023, 8, 14)),
                "Canon",
                "EOS R6",
            ),
            // The JPEG lost its date; the XMP never had one.
            photo("/m/DCIM/IMG_0001.JPG", None, "", ""),
            photo("/m/DCIM/IMG_0001.CR2.xmp", None, "", ""),
            // Same name in another folder is another photo.
            photo("/m/OTHER/IMG_0001.JPG", None, "", ""),
            // Live Photo: HEIC + MOV.
            photo("/m/L/IMG_7.HEIC", Some(d(2022, 5, 1)), "Apple", "iPhone 13"),
            photo("/m/L/img_7.mov", Some(d(2022, 4, 30)), "Apple", "iPhone 13"),
        ];
        let p = plan(&card(), &files, &BTreeMap::new());
        let f = folders(&p);
        assert_eq!(f[0], "Cameras/Canon EOS R6/2023/2023-08");
        assert_eq!(f[1], f[0]);
        assert_eq!(f[2], f[0]);
        assert!(p.placements[1].date_certain);
        assert_eq!(f[3], "Cameras/Other photos/2024/2024-01");
        assert_eq!(f[4], "Cameras/Apple iPhone 13/2022/2022-05");
        assert_eq!(f[5], f[4]);
    }

    #[test]
    fn a_lone_sidecar_goes_with_camera_files() {
        let p = plan(
            &card(),
            &[photo("/m/x.xmp", None, "", "")],
            &BTreeMap::new(),
        );
        assert_eq!(folders(&p), ["Cameras/Other photos/2024/2024-01"]);
    }

    #[test]
    fn month_folders_lists_what_to_read_first() {
        let files = many(3, |_| 1);
        let m = month_folders(&card(), &files);
        assert_eq!(
            m.into_iter().collect::<Vec<_>>(),
            [PathBuf::from("Cameras/Canon EOS R6/2023/2023-08")]
        );
    }

    #[test]
    fn free_names_number_clashes() {
        let taken = |n: &str| ["IMG_0001.JPG", "IMG_0001 (2).JPG", "notes"].contains(&n);
        assert_eq!(free_name("IMG_0002.JPG", taken), "IMG_0002.JPG");
        assert_eq!(free_name("IMG_0001.JPG", taken), "IMG_0001 (3).JPG");
        assert_eq!(free_name("notes", taken), "notes (2)");
        assert_eq!(free_name("a.tar.gz", |n| n == "a.tar.gz"), "a.tar (2).gz");
    }

    #[test]
    fn every_placement_is_inside_a_top_folder() {
        let src = Source::Import {
            from: "../..".into(),
            by_cable_camera: false,
        };
        let files = [
            photo("/m/a.pdf", None, "", ""),
            photo("/m/b.jpg", None, "..", "/"),
        ];
        let p = plan(&src, &files, &BTreeMap::new());
        for x in &p.placements {
            let mut parts = x.folder.components();
            let top = parts
                .next()
                .unwrap()
                .as_os_str()
                .to_string_lossy()
                .into_owned();
            assert!(TOP_FOLDERS.contains(&top.as_str()), "{top}");
            assert!(
                x.folder
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
            );
        }
    }
}
