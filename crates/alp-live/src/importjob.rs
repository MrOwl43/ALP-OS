// SPDX-License-Identifier: AGPL-3.0-or-later
//! Import as alpd runs it: one at a time, over a disk of [`crate::media`],
//! with [`crate::import`] doing the work. This file knows the mounts, the
//! metadata program, the free room and the gallery.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fail::Fail;
use crate::filelist::Filter;
use crate::import::{self, At, Facts, Found, Places, Stop};
use crate::importlist::{self, DiskList};
use crate::layout::{self, Day, Source};
use crate::pick::Picked;
use crate::secret::{self, Hold};
use crate::whose::{self, Notes};
use crate::{archive, cable, filefound, immich, index, media, secret_move};

/// Where the metadata program sees the disk.
const SEEN: &str = "/run/alp-source";
/// The longest it may take for one batch of files: a card reader that is slow
/// to wake, and a second for each file.
fn meta_secs(files: usize) -> u32 {
    60 + u32::try_from(files).unwrap_or(u32::MAX).min(240)
}
/// No answer at all for so long: the disk does not answer any more. Longer
/// than it takes to close in on a single file that hangs the program.
const SILENT_SECS: u64 = 2700;

/// Where an import is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    None,
    Looking,
    /// Looked through; waits for the person's yes.
    Found,
    Running,
    Done,
    Stopped,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Looking => "looking",
            Self::Found => "found",
            Self::Running => "running",
            Self::Done => "done",
            Self::Stopped => "stopped",
        }
    }
}

#[derive(Debug, Default)]
struct Job {
    phase: Phase,
    /// Which look this is: numbers of folders and files are of one look
    /// only, so a choice made on another one's page is refused.
    look: u64,
    media: String,
    label: String,
    /// The disk's notes are kept by this ([`media::known_as`]).
    same: String,
    found: Found,
    at: At,
    /// Where the new files are, as the Files page shows it: the first
    /// folder and how many.
    into: (Option<PathBuf>, usize),
    /// It goes into the Secret folder: everything known about it, also in
    /// this list, belongs to that folder.
    secret: bool,
    /// The file that is copied now, on the disk.
    now: Option<PathBuf>,
    /// Why it stopped: a key, and words for the screen.
    why: Option<(&'static str, String)>,
    started: Option<Instant>,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);
static CANCEL: AtomicBool = AtomicBool::new(false);
static LOOKS: AtomicU64 = AtomicU64::new(0);

fn job() -> std::sync::MutexGuard<'static, Option<Job>> {
    JOB.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn update(f: impl FnOnce(&mut Job)) {
    if let Some(j) = job().as_mut() {
        f(j);
    }
}

/// An import reads the disk or writes the archive now.
pub fn working() -> bool {
    job()
        .as_ref()
        .is_some_and(|j| matches!(j.phase, Phase::Looking | Phase::Running))
}

/// The disk an import works with, so it is not ejected under it.
pub fn uses(media: &str) -> bool {
    working() && job().as_ref().is_some_and(|j| j.media == media)
}

/// Ask it to stop, without waiting.
pub fn ask_stop() {
    CANCEL.store(true, Ordering::Relaxed);
}

/// An import into the Secret folder ends, because the folder is closing.
pub fn stop_secret() {
    if job().as_ref().is_some_and(|j| j.secret) {
        ask_stop();
    }
}

/// What is known about an import into the Secret folder goes when that is
/// closed, once nothing works any more.
pub fn forget_secret() {
    let mut j = job();
    if j.as_ref()
        .is_some_and(|j| j.secret && !matches!(j.phase, Phase::Looking | Phase::Running))
    {
        *j = None;
        filefound::LISTS.forget(filefound::DISK);
    }
}

/// Ask it to stop and wait for it (switching off, closing the archive).
/// `true`: nothing works any more. What is done stays; it goes on later.
pub fn stop(wait: Duration) -> bool {
    let t = Instant::now();
    while working() {
        ask_stop();
        if t.elapsed() >= wait {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200).min(wait.saturating_sub(t.elapsed())));
    }
    true
}

/// Words for the screen, and a key, for each way to end early.
fn why(s: &Stop) -> (&'static str, String) {
    match s {
        Stop::Asked => (
            "import.stopped",
            "Stopped. Everything copied so far is in your archive.".into(),
        ),
        Stop::SourceGone => (
            "import.unplugged",
            "The disk was unplugged. Plug it in again to go on; nothing is copied twice.".into(),
        ),
        Stop::Full { more } => (
            "import.full",
            format!(
                "Your archive needs {} GB more free room for the rest.",
                more.div_ceil(1_000_000_000).max(1)
            ),
        ),
        Stop::Meta => (
            "import.dates",
            "The dates of the photos could not be read, so nothing more was copied. Restart the computer and try again.".into(),
        ),
        Stop::Archive(e) => {
            eprintln!("alpd: import: {e}");
            (
                "import.failed",
                "The archive could not be written. Everything copied so far is in it.".into(),
            )
        }
    }
}

fn ready() -> Result<(), Fail> {
    if !index::is_open() || !archive::is_open() || crate::pool::is_degraded() {
        return Err(Fail::new(
            "archive.not_open",
            "Your archive is not ready. Check that all its disks are plugged in.",
        ));
    }
    if secret_move::working() {
        return Err(Fail::new(
            "secret.move_busy",
            "Files are being moved to the Secret folder. Wait until that is finished.",
        ));
    }
    Ok(())
}

fn places(root: &Path, same: &str, secret: bool) -> Places {
    if secret {
        return Places {
            source: root.into(),
            archive: secret::files(),
            notes: secret::notes().join("import").join(same),
            catalog: secret::catalog(),
            owner: None,
            settle,
            // Not even that it is in the gallery is told in there.
            sent: import::Sent::NONE,
            // Nor is a name of it told outside.
            now: |_| {},
        };
    }
    Places {
        source: root.into(),
        archive: archive::FILES_MNT.into(),
        notes: index::path("alp/import").join(same),
        catalog: index::path("alp/files.catalog"),
        owner: Some(archive::ARCHIVE_UID),
        settle,
        sent: import::Sent {
            list: sent,
            shown: immich::asset_shown,
        },
        now: |at| update(|j| j.now = Some(at.into())),
    }
}

/// The photos that phones sent, as the gallery's list has them.
fn sent(sizes: &std::collections::HashSet<u64>) -> std::io::Result<Vec<import::SentPhoto>> {
    if sizes.is_empty() {
        return Ok(Vec::new());
    }
    let root = Path::new(immich::ORIGINALS)
        .strip_prefix(archive::FILES_MNT)
        .map_err(std::io::Error::other)?;
    let mut v = Vec::new();
    crate::gallerylist::List::new(&index::path("alp")).each(&mut |a| {
        if let (Some(at), true) = (a.store, sizes.contains(&a.size)) {
            v.push(import::SentPhoto {
                id: a.id,
                size: a.size,
                at: root.join(at),
                sha: None,
            });
        }
    })?;
    Ok(v)
}

/// Files that an import left on no list when the power went, or alpd ended,
/// get their lines, beside. `secret`: those in the open folder, with the
/// caller's way into it.
pub fn list_cut(secret: Option<Hold>) {
    let p = places(Path::new("/nonexistent"), "any", secret.is_some());
    let Some(all) = p.notes.parent().map(Path::to_path_buf) else {
        return;
    };
    if !import::was_cut(&all, &p.catalog) {
        return;
    }
    std::thread::spawn(move || {
        static NEVER: AtomicBool = AtomicBool::new(false);
        let word = secret::log_word(secret.as_ref());
        let stop = if secret.is_some() {
            secret_move::looking()
        } else {
            &NEVER
        };
        let line = crate::work::begin(crate::work::Kind::FileList);
        let busy = || working() || secret_move::working();
        match import::list_cut(&all, &p.archive, &p.catalog, &busy, stop) {
            Ok(n) => {
                if n > 0 {
                    eprintln!("alpd: {word}{n} imported files were on no list yet");
                }
                line.done();
            }
            Err(e) => {
                eprintln!("alpd: {word}imported files are on no list: {}", e.kind());
                line.failed();
            }
        }
        drop(secret);
    });
}

/// [`archive::settle`] for [`Places`].
pub(crate) fn settle() -> std::io::Result<()> {
    archive::settle().map_err(std::io::Error::other)
}

/// Files left the archive for the Secret folder: the notes about the disks
/// they came from lose their names. Nothing imports now.
pub(crate) fn forget_names() -> std::io::Result<()> {
    {
        let mut j = job();
        // Its list goes too, so what was found has to be looked for again.
        if j.as_ref()
            .is_some_and(|j| !j.secret && j.phase == Phase::Found)
        {
            *j = None;
        }
    }
    import::forget_names(&index::path("alp/import"))
}

/// Look through the disk `media` (all of it, or the folders `only`). The
/// answer is in [`json()`], phase `found`. `secret`: for the Secret folder,
/// with the caller's way into it.
pub fn look(media: &str, only: Vec<PathBuf>, secret: Option<Hold>) -> Result<(), Fail> {
    ready()?;
    let (label, same) = media::known_as(media)?;
    // Reserved before the disk is opened, which can take long: a second one
    // is told at once, and who waits for the end waits for this too.
    let before = {
        let mut j = job();
        if j.as_ref()
            .is_some_and(|j| matches!(j.phase, Phase::Looking | Phase::Running))
        {
            return Err(busy());
        }
        let before = j.replace(Job {
            phase: Phase::Looking,
            look: LOOKS.fetch_add(1, Ordering::Relaxed) + 1,
            media: media.into(),
            label,
            same: same.clone(),
            secret: secret.is_some(),
            started: Some(Instant::now()),
            ..Job::default()
        });
        CANCEL.store(false, Ordering::Relaxed);
        before
    };
    let m = match media::mount_ro(media) {
        Ok(m) => m,
        Err(f) => {
            *job() = before;
            return Err(f);
        }
    };
    // One that began at the same moment: both write the archive's lists.
    if let Err(f) = ready() {
        *job() = None;
        return Err(f);
    }
    std::thread::spawn(move || {
        let _fell = crate::job::if_it_falls(|| {
            update(|j| {
                j.phase = Phase::Stopped;
                j.why = Some((
                    "import.failed",
                    "Reading the disk or copying stopped because of an error. Everything copied so far is in your archive; try again.".into(),
                ));
            });
        });
        let p = places(&m.root, &same, secret.is_some());
        // A photo binned just now must not count as "imported before".
        let read = read_disk(
            &p.notes.join("done"),
            || {
                let _ = crate::bin_files::look();
            },
            || {
                let _writing = import::writing();
                import::scan(&p, &only, &CANCEL, &mut |f| update(|j| j.found = f))
            },
        );
        update(|j| match read {
            Ok(f) => {
                j.found = f;
                j.phase = Phase::Found;
            }
            Err(s) => {
                j.phase = Phase::Stopped;
                j.why = Some(why(&s));
            }
        });
        drop(secret);
    });
    Ok(())
}

/// Looks at the recycle bin, then reads the disk; and once more when a look
/// after it forgot what the disk had (`done`): something was binned while the
/// disk was read.
fn read_disk<T>(done: &Path, mut look: impl FnMut(), mut scan: impl FnMut() -> T) -> T {
    look();
    let had = done.exists();
    let res = scan();
    look();
    if had && !done.exists() {
        return scan();
    }
    res
}

fn busy() -> Fail {
    Fail::new("import.busy", "An import is running already.")
}

/// Is the import that waits one into the Secret folder?
pub fn for_secret() -> bool {
    job().as_ref().is_some_and(|j| j.secret)
}

/// What of a look's finds is imported.
#[derive(Debug, Clone)]
pub enum Choice {
    All,
    Files(Picked<Filter>),
}

fn is_look(j: &Job, of: Option<u64>) -> bool {
    of.is_none_or(|n| n == j.look)
}

fn nothing() -> Fail {
    Fail::new("import.nothing", "Choose a disk to import from first.")
}

/// What was looked up for the Secret folder is told only to who is in it.
fn found(j: Option<&Job>, secret: bool) -> Option<Places> {
    j.filter(|j| j.phase == Phase::Found && j.secret == secret)
        // Only the notes are read, not the disk.
        .map(|j| places(Path::new("/nonexistent"), &j.same, j.secret))
}

/// The list of the last look, while it waits for the person's choice.
/// `secret`: as at [`look`]. `of`: the look the page shows, when it says so.
pub fn list(of: Option<u64>, secret: Option<&Hold>) -> Result<DiskList, Fail> {
    ready()?;
    let g = job();
    found(g.as_ref().filter(|j| is_look(j, of)), secret.is_some())
        .map(|p| DiskList::new(&p))
        .ok_or_else(nothing)
}

/// The calendar day of files' dates here: with the offset the time zone had
/// at that time, for in summer it is another one than in winter.
#[derive(Default)]
pub struct Days {
    known: RefCell<HashMap<i64, i64>>,
}

/// Two changes of a zone's offset are weeks apart.
const WEEK: i64 = 7 * 86_400;

impl Days {
    /// Asks for all of these at once.
    pub fn learn(&self, at: impl IntoIterator<Item = i64>) {
        let mut k = self.known.borrow_mut();
        let mut new: Vec<i64> = at.into_iter().filter(|t| !k.contains_key(t)).collect();
        new.sort_unstable();
        new.dedup();
        if new.is_empty() {
            return;
        }
        // Without an answer: the offset of now, as good as it gets.
        let all = offsets(&new).unwrap_or_else(|| vec![zone_seconds(); new.len()]);
        k.extend(new.into_iter().zip(all));
    }

    /// The times whose offsets tell the one of `secs`.
    pub fn around(secs: i64) -> [i64; 2] {
        let from = secs.div_euclid(WEEK).saturating_mul(WEEK);
        [from, from.saturating_add(WEEK)]
    }

    pub fn day(&self, secs: i64) -> Day {
        let get = |t: i64| self.known.borrow().get(&t).copied();
        let zone = get(secs).unwrap_or_else(|| {
            let [from, to] = Self::around(secs);
            self.learn([from, to]);
            match (get(from), get(to)) {
                (Some(a), Some(b)) if a == b => a,
                _ => {
                    self.learn([secs]);
                    get(secs).unwrap_or(0)
                }
            }
        });
        day_of(secs.saturating_add(zone))
    }
}

/// The offsets of the computer's time zone at these times.
fn offsets(at: &[i64]) -> Option<Vec<i64>> {
    // Up to the year 9999, as far as `date` goes.
    const FAR: i64 = 253_402_214_400;
    let ask: String = at
        .iter()
        .map(|t| format!("@{}\n", t.clamp(&-FAR, &FAR)))
        .collect();
    let mut child = Command::new("date")
        .args(["-f", "-", "+%z"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let pipe = child.stdin.take();
    let w = std::thread::spawn(move || pipe.map(|mut p| p.write_all(ask.as_bytes())));
    let o = child.wait_with_output();
    let _ = w.join();
    let all: Vec<i64> = String::from_utf8_lossy(&o.ok()?.stdout)
        .lines()
        .filter_map(crate::clock::parse_offset)
        .collect();
    (all.len() == at.len()).then_some(all)
}

/// Import what [`look`] found: all of it, or only what was chosen.
/// `of`: the look the choice was made on. `secret`: as at [`look`].
/// `whose`: under this name everything from a phone stands in Files.
pub fn start(
    of: Option<u64>,
    picked: Choice,
    secret: Option<Hold>,
    whose: Option<String>,
) -> Result<(), Fail> {
    ready()?;
    let (media, same, label) = {
        let mut g = job();
        let j = g
            .as_mut()
            .filter(|j| j.phase == Phase::Found && j.secret == secret.is_some() && is_look(j, of))
            .ok_or_else(nothing)?;
        match &picked {
            Choice::All => {}
            Choice::Files(p) => {
                if p.is_empty() {
                    return Err(Fail::new(
                        "import.nothing",
                        "Choose at least one file to import.",
                    ));
                }
            }
        }
        j.phase = Phase::Running;
        j.started = Some(Instant::now());
        CANCEL.store(false, Ordering::Relaxed);
        (j.media.clone(), j.same.clone(), j.label.clone())
    };
    if secret.is_some() {
        secret::lists_free();
    }
    // A move that began at the same moment: both write the archive's lists.
    if let Err(f) = ready() {
        update(|j| j.phase = Phase::Found);
        return Err(f);
    }
    // The same disk, still plugged in, or nothing.
    let there = || {
        media::known_as(&media).and_then(|(_, now)| {
            (now == same).then_some(()).ok_or_else(|| {
                Fail::new("import.unplugged", "The disk is not plugged in any more.")
            })
        })
    };
    // Looked at again once it is open: the name may have gone to another.
    let m = match there()
        .and_then(|()| media::mount_ro(&media))
        .and_then(|m| there().map(|()| m))
    {
        Ok(m) => m,
        Err(f) => {
            // A disk that is there but does not open was not unplugged.
            let said = if there().is_ok() {
                (f.key, f.message.clone())
            } else {
                why(&Stop::SourceGone)
            };
            update(|j| {
                j.phase = Phase::Stopped;
                j.why = Some(said);
            });
            return Err(f);
        }
    };
    std::thread::spawn(move || {
        let _fell = crate::job::if_it_falls(|| {
            update(|j| {
                j.phase = Phase::Stopped;
                j.why = Some((
                    "import.failed",
                    "Reading the disk or copying stopped because of an error. Everything copied so far is in your archive; try again.".into(),
                ));
            });
        });
        // Waits while the recycle bin erases.
        let _writing = import::writing();
        let p = places(&m.root, &same, secret.is_some());
        let kept = match &picked {
            Choice::All => Ok(()),
            Choice::Files(f) => importlist::keep(&p, f).map(|_| ()),
        };
        if let Err(e) = kept {
            update(|j| {
                j.phase = Phase::Stopped;
                j.why = Some(why(&Stop::Archive(e.to_string())));
            });
            return;
        }
        // Unknown: then the end says no folders, never those of before.
        let before = match std::fs::metadata(&p.catalog) {
            Ok(m) => Some(m.len()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(0),
            Err(_) => None,
        };
        let phone = cable::is_phone(&same);
        // The Secret folder keeps no notes about whose a photo is.
        let whose = whose.filter(|_| phone && secret.is_none());
        let source = Source::Import {
            from: whose.clone().unwrap_or(label),
            by_cable_camera: phone,
        };
        // The gallery never hears of what is in the Secret folder.
        if secret.is_none() {
            immich::note_imports();
        }
        let days = Days::default();
        let mut meta = Exif {
            root: m.root.clone(),
        };
        let res = import::run(
            &p,
            &source,
            &mut meta,
            // Never so far that the photo service would be paused.
            &|| {
                index::usage(archive::FILES_MNT)
                    .map(|(size, free)| free.saturating_sub(index::reserve(size)))
                    .ok_or_else(|| "its free room could not be read".into())
            },
            &|t| days.day(t),
            &CANCEL,
            &mut |at| update(|j| j.at = at),
        );
        let at = match &res {
            Ok(a) | Err((_, a)) => *a,
        };
        eprintln!(
            "alpd: {}import: {} photos, {} videos, {} there already, {} not read, {}",
            secret::log_word(secret.as_ref()),
            at.photos,
            at.videos,
            at.same,
            at.failed,
            if res.is_ok() { "done" } else { "stopped" }
        );
        let mut into = before.map_or((None, 0), |b| import::added(&p.catalog, b));
        if let (Some(name), Some(b)) = (&whose, before)
            && into.0.is_some()
        {
            if let Err(e) = cable::is_called(&same, name) {
                eprintln!("alpd: import: the phone's name was not noted: {e}");
            }
            match stand_under(&p.catalog, b, name, &Notes::new(&index::path("alp"))) {
                Ok(()) => into.0 = Some(name.into()),
                // They stand under the camera they name.
                Err(e) => eprintln!("alpd: import: whose they are was not noted: {e}"),
            }
        }
        if secret.is_none()
            && at.photos + at.videos > 0
            && let Err(e) = immich::show_noted()
        {
            // The files are safe; `immich::imports_tick` tries again.
            eprintln!("alpd: import: the gallery was not told: {}", e.message);
        }
        update(|j| {
            j.at = at;
            j.now = None;
            j.into = into;
            j.phase = if res.is_ok() {
                Phase::Done
            } else {
                Phase::Stopped
            };
            j.why = res.err().map(|(s, _)| why(&s));
        });
        drop(secret);
    });
    Ok(())
}

/// What was added to the catalog from `from` on came from a phone: it stands
/// under `name` in Files.
fn stand_under(catalog: &Path, from: u64, name: &str, notes: &Notes) -> std::io::Result<()> {
    /// Written at a time: a phone can hold very many.
    const LOT: usize = 10_000;
    let mut by: HashMap<&'static str, Vec<String>> = HashMap::new();
    let put = |folder: &str, ids: &mut Vec<String>| -> std::io::Result<()> {
        if !ids.is_empty() {
            notes.put(ids, name, folder)?;
            ids.clear();
        }
        Ok(())
    };
    import::each_added(catalog, from, &mut |at| {
        let file = at.file_name().unwrap_or_default().to_string_lossy();
        let folder = whose::folder_of(&file);
        let ids = by.entry(folder).or_default();
        ids.push(whose::id_of(&at));
        if ids.len() >= LOT {
            put(folder, ids)?;
        }
        Ok(())
    })?;
    for (folder, mut ids) in by {
        put(folder, &mut ids)?;
    }
    Ok(())
}

/// Seconds to add to UTC for the server's time zone now.
fn zone_seconds() -> i64 {
    Command::new("date")
        .arg("+%z")
        .output()
        .ok()
        .and_then(|o| crate::clock::parse_offset(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or(0)
}

/// The calendar day of a time (seconds since 1970, already in the zone).
/// Outside the years a file can have: [`layout::NO_DAY`].
pub(crate) fn day_of(secs: i64) -> Day {
    // Days to a date (Howard Hinnant's civil_from_days).
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    match (u16::try_from(y), u8::try_from(m), u8::try_from(d)) {
        (Ok(y @ 1980..), Ok(m), Ok(d)) => Day::new(y, m, d),
        _ => None,
    }
    .unwrap_or(layout::NO_DAY)
}

/// Dates and cameras from ExifTool, in a unit of its own: photos come from
/// disks anyone could have written, so the program that reads them sees
/// that disk read-only, none of the archive, has no network, no sockets and
/// no rights (`/run/alp/media` itself is root's alone).
struct Exif {
    root: PathBuf,
}

const ASK: [&str; 19] = [
    // No settings of anybody's; must come first.
    "-config",
    "",
    "-json",
    "-fast",
    "-m",
    "-q",
    "-q",
    "-charset",
    "filename=utf8",
    "-api",
    "LargeFileSupport=1",
    "-api",
    "QuickTimeUTC=1",
    "-Make",
    "-Model",
    "-DateTimeOriginal",
    "-CreateDate",
    "-@",
    "-",
];

/// One name a line: a name with a line break would be read as two, so it
/// stays out (its photo goes by the file's own date). Every line starts
/// with [`SEEN`], so none is read as an option.
fn asked(files: &[PathBuf]) -> String {
    files
        .iter()
        .filter_map(|f| f.to_str())
        .filter(|f| !f.contains(['\n', '\r']))
        .map(|f| format!("{SEEN}/{f}\n"))
        .collect()
}

/// ExifTool's answer by file name below [`SEEN`].
/// `None`: that is none.
fn answers(out: &[u8]) -> Option<HashMap<String, Facts>> {
    let v: Value = serde_json::from_slice(out).ok()?;
    let text = |v: &Value| match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        // A model that is only digits.
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let all = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let name = f["SourceFile"].as_str()?.strip_prefix(SEEN)?;
            let day = |k: &str| f[k].as_str().and_then(Day::parse);
            Some((
                name.trim_start_matches('/').to_string(),
                Facts {
                    taken: day("DateTimeOriginal").or_else(|| day("CreateDate")),
                    make: text(&f["Make"]),
                    model: text(&f["Model"]),
                },
            ))
        })
        .collect();
    Some(all)
}

/// The locked-down unit ExifTool runs in (`systemd-run -p`).
const UNIT: [&str; 22] = [
    "DynamicUser=yes",
    // An old computer's disk (ext4, HFS+) has folders only their
    // owner may open. It may read past that, and nothing else.
    "AmbientCapabilities=CAP_DAC_READ_SEARCH",
    "CapabilityBoundingSet=CAP_DAC_READ_SEARCH",
    "PrivateNetwork=yes",
    // No sockets at all. Through systemd-run this is an empty list:
    // "none" works only in unit files; here systemd refused the whole
    // unit, so ExifTool never started (QA 0.3.0 #1).
    "RestrictAddressFamilies=",
    "ProtectSystem=strict",
    "ProtectHome=yes",
    "PrivateTmp=yes",
    "PrivateDevices=yes",
    "ProtectProc=invisible",
    "ProtectKernelTunables=yes",
    "ProtectControlGroups=yes",
    "RestrictNamespaces=yes",
    "LockPersonality=yes",
    "NoNewPrivileges=yes",
    "SystemCallArchitectures=native",
    // This set lacks the call that opens a file by its number,
    // which with the right above would reach past these folders.
    "SystemCallFilter=@system-service",
    "InaccessiblePaths=-/var/lib/alp -/var/lib/alp-index -/var/lib/alp-pool -/var/lib/immich -/var/lib/private -/var/log -/etc/shadow -/etc/gshadow -/etc/ssh -/run/credentials",
    // /run/alp holds the open pool, the photo database password and
    // the API's token. An empty folder replaces it; the disk itself is
    // still bound in below (systemd binds from the host's view).
    "TemporaryFileSystem=/run/alp:ro",
    "MemoryMax=1G",
    "TasksMax=16",
    "LimitCORE=0",
];

impl Exif {
    /// The program with `args` and `list` on its input; its output.
    /// The person's stop ends it.
    fn run(&self, args: &[&str], list: String, secs: u32) -> std::io::Result<std::process::Output> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let unit = format!(
            "alp-photo-dates-{}-{}.service",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let mut c = Command::new("systemd-run");
        c.args(["--quiet", "--pipe", "--wait", "--collect", "--unit", &unit]);
        for p in UNIT {
            c.args(["-p", p]);
        }
        c.args(["-p", &format!("RuntimeMaxSec={secs}")]);
        c.args([
            "-p",
            &format!("BindReadOnlyPaths={}:{SEEN}", self.root.display()),
        ]);
        c.arg("exiftool").args(args);
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .and_then(|mut child| {
                // Written from beside: a full pipe on both sides would hang.
                let pipe = child.stdin.take();
                let w = std::thread::spawn(move || {
                    pipe.map_or(Ok(()), |mut p| p.write_all(list.as_bytes()))
                });
                let out = child.stdout.take();
                let ended = AtomicBool::new(false);
                std::thread::scope(|s| {
                    s.spawn(|| {
                        while !ended.load(Ordering::Relaxed) {
                            if CANCEL.load(Ordering::Relaxed) {
                                let _ = Command::new("systemctl")
                                    .args(["kill", "--signal=SIGKILL", &unit])
                                    .stderr(Stdio::null())
                                    .status();
                            }
                            std::thread::sleep(Duration::from_millis(200));
                        }
                    });
                    // Some hundred files' dates; more is no answer.
                    let mut stdout = Vec::new();
                    let read =
                        out.map_or(Ok(0), |o| o.take(MOST_ANSWER + 1).read_to_end(&mut stdout));
                    // Its end is closed by now: a program that still writes
                    // ends at that.
                    let status = child.wait();
                    ended.store(true, Ordering::Relaxed);
                    let wrote = w
                        .join()
                        .unwrap_or_else(|_| Err(std::io::Error::other("no list was given")));
                    read?;
                    // It did not take the whole list: some files' dates are
                    // missing without a word.
                    wrote?;
                    if stdout.len() as u64 > MOST_ANSWER {
                        return Err(std::io::Error::other("the answer is too long"));
                    }
                    Ok(std::process::Output {
                        status: status?,
                        stdout,
                        stderr: Vec::new(),
                    })
                })
            })
    }
}

const MOST_ANSWER: u64 = 16 << 20;

type Answers = HashMap<String, Facts>;

/// Asks for `files`; where the program breaks on them, for each half, so
/// one bad file costs only its own date. `ask`: the answers, or `None` when
/// it broke. `works`: does it work at all? `over`: asked before each run;
/// `true`: no more of them (the person's stop, or no answer for too long);
/// the caller then uses none of the answers.
fn read_in_parts(
    files: &[PathBuf],
    ask: &dyn Fn(&[PathBuf]) -> Option<Answers>,
    works: &dyn Fn() -> bool,
    over: &dyn Fn() -> bool,
) -> Option<Answers> {
    if over() {
        return Some(HashMap::new());
    }
    if let Some(a) = ask(files) {
        return Some(a);
    }
    // A run that was ended says nothing about the files or the program.
    if over() {
        return Some(HashMap::new());
    }
    if !works() {
        return None;
    }
    if files.len() < 2 {
        return Some(HashMap::new());
    }
    let (a, b) = files.split_at(files.len() / 2);
    let mut all = read_in_parts(a, ask, works, over)?;
    all.extend(read_in_parts(b, ask, works, over)?);
    Some(all)
}

impl import::Meta for Exif {
    fn read(&mut self, files: &[PathBuf]) -> Option<Vec<Facts>> {
        // The last answer: a slow card is read to its end as long as some of
        // it can be read.
        let since = Cell::new(Instant::now());
        let ask = |files: &[PathBuf]| {
            let list = asked(files);
            if list.is_empty() {
                return Some(HashMap::new());
            }
            // A file it cannot read makes it end with an error, with an
            // answer for the others all the same: only no answer is a break.
            let o = self.run(&ASK, list, meta_secs(files.len())).ok()?;
            let all = answers(&o.stdout)?;
            since.set(Instant::now());
            Some(all)
        };
        let works = || match self.run(&["-ver"], String::new(), meta_secs(0)) {
            Ok(o) if o.status.success() && !o.stdout.is_empty() => true,
            r => {
                // Only the status: no file names reach the log.
                let how = r.map_or_else(|e| e.kind().to_string(), |o| o.status.to_string());
                eprintln!("alpd: import: ExifTool does not start ({how})");
                false
            }
        };
        let silent = Cell::new(false);
        let over = || {
            if since.get().elapsed() > Duration::from_secs(SILENT_SECS) {
                silent.set(true);
            }
            CANCEL.load(Ordering::Relaxed) || silent.get()
        };
        // Stopped: the caller sees that itself and copies none of them.
        let mut by = read_in_parts(files, &ask, &works, &over)?;
        if silent.get() && !CANCEL.load(Ordering::Relaxed) {
            // Not filed under a wrong day: the person is told and tries again.
            eprintln!("alpd: import: no answer about the photos' dates for too long");
            return None;
        }
        Some(
            files
                .iter()
                .map(|f| f.to_str().and_then(|f| by.remove(f)).unwrap_or_default())
                .collect(),
        )
    }
}

/// `state.import`: only for a signed-in console (it names the disk).
pub fn json() -> Value {
    let g = job();
    let Some(j) = g.as_ref() else {
        return json!({"phase": "none"});
    };
    let speed = j
        .started
        .filter(|_| j.phase == Phase::Running && j.at.bytes > 0)
        .map(|t| j.at.bytes / t.elapsed().as_secs().max(1));
    let left = speed
        .filter(|s| *s > 0)
        .map(|s| j.at.all_bytes.saturating_sub(j.at.bytes) / s);
    json!({
        "phase": j.phase.name(),
        "look": j.look,
        "secret": j.secret,
        "media": j.media,
        "label": j.label,
        "phone": cable::is_phone(&j.same),
        "found": {"photos": j.found.photos, "videos": j.found.videos, "beside": j.found.beside, "bytes": j.found.bytes,
                  "known": j.found.known, "unread": j.found.unread, "left": j.found.left},
        "files": j.at.files, "all_files": j.at.all_files,
        "bytes": j.at.bytes, "all_bytes": j.at.all_bytes,
        "photos": j.at.photos, "videos": j.at.videos,
        "same": j.at.same, "failed": j.at.failed,
        "seconds_left": left,
        // For the disk `media`, as `media/file` takes it.
        "now": j.now.as_ref().and_then(|at| {
            let names: Vec<&str> = at.iter().map(|n| n.to_str()).collect::<Option<_>>()?;
            Some(json!({"name": names.last(), "key": {"path": names}}))
        }),
        "into": {"first": j.into.0.as_ref().map(|p| p.iter()
                    .map(|n| n.to_string_lossy()).collect::<Vec<_>>()),
                 "count": j.into.1},
        "error": j.why.as_ref().map(|(k, m)| json!({"key": k, "message": m})),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn systemd_run_takes_every_setting() {
        // Through systemd-run, "none" is read as a socket family's name
        // and the whole unit is refused (QA 0.3.0 #1: no import worked).
        for p in UNIT {
            assert!(!p.ends_with("=none"), "{p}");
        }
        assert!(UNIT.contains(&"RestrictAddressFamilies="));
    }

    #[test]
    fn what_came_from_a_phone_stands_under_its_name() {
        let d = std::env::temp_dir().join(format!("alp-whose-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (catalog, notes) = (d.join("files.catalog"), Notes::new(&d));
        let line = |n: &str| {
            format!(
                "{} 5 2026-12-10 Cameras/Google%20Pixel/2026/{n}\n",
                "0".repeat(64)
            )
        };
        let before = line("old.jpg");
        let new = line("IMG_1.jpg") + &line("Screenshot_1.png");
        std::fs::write(&catalog, before.clone() + &new).unwrap();
        stand_under(&catalog, before.len() as u64, "Mum", &notes).unwrap();
        let w = notes.load();
        let stands = |n: &str| {
            let at = PathBuf::from("Cameras/Google Pixel/2026").join(n);
            let p = w.imported(&at, "Google Pixel".into());
            (p.device, p.from)
        };
        assert_eq!(stands("old.jpg").0, "Google Pixel");
        assert_eq!(stands("IMG_1.jpg").0, "Mum");
        assert_eq!(
            stands("Screenshot_1.png"),
            ("Mum".into(), "Screenshots".into())
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn days_from_seconds() {
        let d = |s| {
            let d = day_of(s);
            (d.year(), d.month(), d.day())
        };
        assert_eq!(d(1_692_008_521), (2023, 8, 14));
        assert_eq!(d(951_782_400), (2000, 2, 29));
        assert_eq!(d(951_782_399), (2000, 2, 28));
        assert_eq!(d(1_704_067_199), (2023, 12, 31));
        assert_eq!(d(0), (1971, 1, 1));
        assert_eq!(d(i64::MAX / 2), (1971, 1, 1));
        assert_eq!(d(300_000_000), (1971, 1, 1), "1979");
    }

    #[test]
    fn a_look_for_the_secret_folder_is_told_only_there() {
        for secret in [true, false] {
            let j = Job {
                phase: Phase::Found,
                secret,
                ..Job::default()
            };
            assert!(found(Some(&j), secret).is_some());
            assert!(found(Some(&j), !secret).is_none());
        }
        assert!(found(None, false).is_none());
    }

    #[test]
    fn a_disk_is_read_again_when_something_was_binned_meanwhile() {
        let done = std::env::temp_dir().join(format!("alp-read-{}", std::process::id()));
        for (binned, reads) in [(false, 1), (true, 2)] {
            std::fs::write(&done, "").unwrap();
            let (mut looks, mut scans) = (0, 0);
            read_disk(
                &done,
                || {
                    looks += 1;
                    if binned && looks == 2 {
                        let _ = std::fs::remove_file(&done);
                    }
                },
                || scans += 1,
            );
            assert_eq!(scans, reads);
        }
        let _ = std::fs::remove_file(&done);
    }

    #[test]
    fn names_never_become_options() {
        let files = ["-execute.jpg", "a\n-delete_original!.jpg", "DCIM/1.jpg"].map(PathBuf::from);
        assert_eq!(
            asked(&files),
            format!("{SEEN}/-execute.jpg\n{SEEN}/DCIM/1.jpg\n")
        );
    }

    #[test]
    fn one_bad_file_costs_only_its_own_date() {
        let files: Vec<PathBuf> = (0..9).map(|n| format!("{n}.jpg").into()).collect();
        let ask = |f: &[PathBuf]| {
            (!f.contains(&"5.jpg".into())).then(|| {
                f.iter()
                    .map(|f| (f.to_string_lossy().into_owned(), Facts::default()))
                    .collect::<HashMap<_, _>>()
            })
        };
        let all = read_in_parts(&files, &ask, &|| true, &|| false).unwrap();
        assert_eq!(all.len(), 8);
        assert!(!all.contains_key("5.jpg"));
        assert_eq!(read_in_parts(&files, &ask, &|| false, &|| false), None);
        // Stopped, or out of time: nothing more is asked.
        let never = |_: &[PathBuf]| panic!("asked after the end");
        let none = read_in_parts(&files, &never, &|| true, &|| true).unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn a_file_that_hangs_the_program_does_not_end_the_import() {
        let files: Vec<PathBuf> = (0..1000).map(|n| format!("{n}.jpg").into()).collect();
        for bad in [0, 1, 240, 999] {
            // Seconds since the last answer; a hang costs the whole limit.
            let silent = Cell::new(0u64);
            let name = format!("{bad}.jpg");
            let ask = |f: &[PathBuf]| {
                if f.contains(&PathBuf::from(&name)) {
                    silent.set(silent.get() + u64::from(meta_secs(f.len())));
                    return None;
                }
                silent.set(0);
                Some(
                    f.iter()
                        .map(|f| (f.to_string_lossy().into_owned(), Facts::default()))
                        .collect::<HashMap<_, _>>(),
                )
            };
            let over = || silent.get() > SILENT_SECS;
            let all = read_in_parts(&files, &ask, &|| true, &over).unwrap();
            assert_eq!(all.len(), files.len() - 1, "{bad}");
        }
    }

    #[test]
    fn answers_by_name() {
        let out = br#"[{"SourceFile":"/run/alp-source/DCIM/1.jpg","Make":"Canon","Model":6,
            "DateTimeOriginal":"2023:08:14 10:22:01"},
            {"SourceFile":"/run/alp-source/v.mp4","CreateDate":"2022:01:02 03:04:05"},
            {"SourceFile":"/etc/shadow","Make":"x"},
            {"SourceFile":"/run/alp-source/bad.jpg","DateTimeOriginal":"0000:00:00 00:00:00","Make":" "}]"#;
        let a = answers(out).unwrap();
        assert_eq!(a.len(), 3);
        assert_eq!(a["DCIM/1.jpg"].taken, Day::new(2023, 8, 14));
        assert_eq!(a["DCIM/1.jpg"].model.as_deref(), Some("6"));
        assert_eq!(a["v.mp4"].taken, Day::new(2022, 1, 2));
        assert_eq!(a["bad.jpg"], Facts::default());
        assert!(answers(b"no json").is_none());
    }
}
