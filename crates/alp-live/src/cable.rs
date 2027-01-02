// SPDX-License-Identifier: AGPL-3.0-or-later
//! Phones by cable (demo 0.70, Import; ADR 0112): which are plugged in, and
//! their photos to read.
//!
//! A phone is a stranger like a disk from anywhere. alpd itself never speaks
//! with it: it only reads what the kernel says about the plug. A unit
//! of its own, as a user of its own, speaks with the phone and shows its files
//! at one place ([`ROOT`]), to read only; alpd looks at how that is mounted
//! before it reads a byte. The unit begins when a person asks for this phone
//! on the Import page, and ends when the phone is gone.
//!
//! A phone shows nothing until its owner allows it there. Until then the unit
//! tries again by itself, and [`open`] says [`WAITS`].

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use serde_json::{Value, json};

use crate::fail::{Fail, display_safe};
use crate::media::MountedMedia;
use crate::{index, layout, whose, within};

/// Is a phone by cable offered at all? Only with its unit in the image: a way
/// that does not lead to the end is not shown. A test holds the two together.
const OFFERED: bool = false;

/// The unit's own folders: one for each phone, named by its plug.
const ROOT: &str = "/run/alp/phone";
const UNIT: &str = "alp-phone";
/// The key of an answer that means: ask again, the person has to do
/// something on the phone.
pub const WAITS: &str = "import.phone_waits";
/// A phone that hangs must not hold a page.
const ANSWER: Duration = Duration::from_secs(4);
const SYSTEMD: Duration = Duration::from_secs(20);

const APPLE: &str = "05ac";
/// iPhones and iPads that are switched on.
const IPHONES: std::ops::RangeInclusive<u16> = 0x1290..=0x12af;

/// A phone that is plugged in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phone {
    pub id: String,
    /// What it calls itself on the cable.
    pub name: String,
    pub apple: bool,
    /// Where it is plugged in now: another one after each plug.
    plug: String,
    /// What stays the same when it is plugged in again.
    same: String,
}

/// What the kernel says about everything at the plugs.
const USB: &str = "/sys/bus/usb/devices";

/// The phones at the plugs of `usb`, by what stays the same of each.
fn plugged(usb: &Path) -> BTreeMap<String, Phone> {
    let mut all = BTreeMap::new();
    for e in fs::read_dir(usb).into_iter().flatten().flatten() {
        let at = e.path();
        // Its parts have a colon in their names.
        if e.file_name().to_string_lossy().contains(':') {
            continue;
        }
        let word = |n: &str| word_of(&at.join(n));
        let (vendor, product) = (word("idVendor"), word("idProduct"));
        let (Ok(bus), Ok(dev)) = (word("busnum").parse::<u16>(), word("devnum").parse::<u16>())
        else {
            continue;
        };
        let number = u16::from_str_radix(&product, 16).unwrap_or(0);
        let apple = vendor == APPLE && IPHONES.contains(&number);
        if !apple && !shows_files(&at) {
            continue;
        }
        let same: String = format!("phone-{vendor}-{product}-{}", word("serial"))
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .take(128)
            .collect();
        let phone = Phone {
            id: String::new(),
            name: layout::clean_name(&display_safe(&word("product"), 64), ""),
            apple,
            plug: format!("{bus:03}-{dev:03}"),
            same: same.to_ascii_lowercase(),
        };
        all.insert(phone.same.clone(), phone);
    }
    all
}

/// One word of the kernel's about a plug; "" when it has none to say.
fn word_of(at: &Path) -> String {
    let mut w = fs::read_to_string(at).unwrap_or_default();
    w.truncate(w.trim_end().len());
    w
}

/// It offers its files: one of its parts calls itself MTP. Android's is there
/// from the start, and empty until "File transfer" is chosen on the phone. A
/// phone with its developer settings on offers it only then.
fn shows_files(at: &Path) -> bool {
    (fs::read_dir(at).into_iter().flatten().flatten())
        .filter(|e| e.file_name().to_string_lossy().contains(':'))
        .any(|e| word_of(&e.path().join("interface")) == "MTP")
}

/// Numbers for the phones of this start of alpd: a phone that is plugged in
/// again is the same one, and a copy can go on.
static IDS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// The phones that are plugged in now; none while they are not [`OFFERED`].
pub fn list() -> Vec<Phone> {
    if !OFFERED {
        return Vec::new();
    }
    let all = plugged(Path::new(USB));
    let mut ids = IDS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut out: Vec<Phone> = Vec::new();
    for (same, p) in all {
        let id = match ids.get(&same) {
            Some(id) => id.clone(),
            None => {
                // Without a number there is no phone to ask for.
                let Ok(id) = crate::media::new_id() else {
                    continue;
                };
                ids.insert(same, id.clone());
                id
            }
        };
        out.push(Phone { id, ..p });
    }
    drop(ids);
    let_go_of_the_gone(&out);
    out
}

/// `state.cable`: for a signed-in console.
pub fn json() -> Value {
    let one = |p: &Phone| {
        let kind = if p.apple { "iphone" } else { "phone" };
        json!({"id": p.id, "name": p.name, "kind": kind, "whose": whose_is(&p.same)})
    };
    list().iter().map(one).collect::<Vec<_>>().into()
}

/// The phone `id`, while it is plugged in. Anything else is asked for at no
/// cost.
pub fn find(id: &str) -> Option<Phone> {
    let known = IDS.lock().unwrap_or_else(PoisonError::into_inner);
    if !known.values().any(|i| i == id) {
        return None;
    }
    drop(known);
    list().into_iter().find(|p| p.id == id)
}

impl Phone {
    /// As [`crate::media::known_as`]: its name, and what its notes go by.
    pub fn known_as(&self) -> (String, String) {
        (self.name.clone(), self.same.clone())
    }

    fn unit(&self) -> String {
        format!("{UNIT}@{}.service", self.plug)
    }

    fn place(&self) -> PathBuf {
        Path::new(ROOT).join(&self.plug)
    }

    /// Its photos, to read. [`WAITS`]: nothing to see yet; asking again is
    /// right until the person gives up.
    pub fn open(&self) -> Result<MountedMedia, Fail> {
        let m = self.opened().and_then(|m| match answers(&m.root) {
            true => Ok(m),
            false => Err(waits()),
        });
        m.map_err(|f| {
            // Begins at once, and is no work when it runs already.
            let mut c = Command::new("systemctl");
            c.args(["start", "--no-block", &self.unit()]);
            match within::output(&mut c, SYSTEMD) {
                Ok(o) if o.status.success() => f,
                Ok(o) => no_unit(&String::from_utf8_lossy(&o.stderr)),
                Err(e) => no_unit(&e.to_string()),
            }
        })
    }

    /// Nothing reads it any more.
    pub fn close(&self) {
        let mut c = Command::new("systemctl");
        c.args(["stop", "--no-block", &self.unit()]);
        let _ = within::output(&mut c, SYSTEMD);
    }

    /// Its photos, when they can be read already.
    pub fn opened(&self) -> Result<MountedMedia, Fail> {
        let at = self.place();
        let mounts = crate::mountinfo().map_err(|e| no_unit(&e.to_string()))?;
        match mounted(&mounts, &at.to_string_lossy()) {
            None => return Err(waits()),
            Some(false) => return Err(no_unit("it is not mounted to read only")),
            Some(true) => {}
        }
        // An iPhone shows its databases beside its photos.
        let root = if self.apple { at.join("DCIM") } else { at };
        Ok(MountedMedia {
            id: self.id.clone(),
            root,
        })
    }
}

fn waits() -> Fail {
    Fail::new(
        WAITS,
        "Waiting for the phone. Unlock it and allow it there.",
    )
}

fn no_unit(why: &str) -> Fail {
    eprintln!("alpd: phone by cable: {}", display_safe(why.trim(), 300));
    Fail::new(
        "media.failed",
        "ALPArchive could not read this phone. Unplug it, plug it in again and try once more.",
    )
}

/// How `at` is mounted: `None` not at all, `Some(true)` as a phone has to
/// be: by a program without rights, to read only, and nothing on it can be
/// run, be a device or give rights.
fn mounted(mountinfo: &str, at: &str) -> Option<bool> {
    let l = (mountinfo.lines().rev())
        .map(|l| l.split(' ').collect::<Vec<_>>())
        .find(|w| w.get(4) == Some(&at))?;
    let kind = (l.iter().position(|w| *w == "-")).and_then(|n| l.get(n + 1));
    let has: Vec<&str> = l.get(5).map_or(Vec::new(), |o| o.split(',').collect());
    let safe = ["ro", "nosuid", "nodev", "noexec"];
    Some(kind.is_some_and(|k| k.starts_with("fuse")) && safe.iter().all(|o| has.contains(o)))
}

/// Does it show anything in time? Asked beside: a phone can hang for good.
/// One question at a time, so that no more than one thread waits for it.
fn answers(root: &Path) -> bool {
    static ASKING: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
    let done = Arc::new(AtomicBool::new(false));
    {
        let mut asking = ASKING.lock().unwrap_or_else(PoisonError::into_inner);
        if asking.as_ref().is_some_and(|d| !d.load(Ordering::Relaxed)) {
            return false;
        }
        *asking = Some(done.clone());
    }
    let (say, heard) = mpsc::channel();
    let root = root.to_path_buf();
    std::thread::spawn(move || {
        let some = fs::read_dir(root).is_ok_and(|mut d| d.next().is_some_and(|e| e.is_ok()));
        let _ = say.send(some);
        done.store(true, Ordering::Relaxed);
    });
    heard.recv_timeout(ANSWER).unwrap_or(false)
}

/// The units of phones that were unplugged end. They would try for ever.
fn let_go_of_the_gone(there: &[Phone]) {
    for e in fs::read_dir(ROOT).into_iter().flatten().flatten() {
        let plug = e.file_name().to_string_lossy().into_owned();
        if !is_plug(&plug) || there.iter().any(|p| p.plug == plug) {
            continue;
        }
        let mut c = Command::new("systemctl");
        c.args(["stop", "--no-block", &format!("{UNIT}@{plug}.service")]);
        let _ = within::output(&mut c, SYSTEMD);
    }
}

/// `003-017`: never any other unit's name.
fn is_plug(w: &str) -> bool {
    w.len() == 7
        && w.bytes().enumerate().all(|(n, b)| match n {
            3 => b == b'-',
            _ => b.is_ascii_digit(),
        })
}

// ------------------------------------------------------- whose phone it is

/// Do these notes of an import ([`crate::media::known_as`]) belong to a phone?
pub fn is_phone(same: &str) -> bool {
    same.starts_with("phone-")
}

/// Under which name the photos of each phone go: one line for each.
fn names() -> PathBuf {
    index::path("alp/cable.names")
}

fn whose_is(same: &str) -> Option<String> {
    whose_in(&names(), same)
}

fn whose_in(at: &Path, same: &str) -> Option<String> {
    let all = fs::read_to_string(at).ok()?;
    let (_, name) = (all.lines().filter_map(|l| l.split_once(' '))).rfind(|(s, _)| *s == same)?;
    whose::own_name(name)
}

/// The phone of these notes goes by `name` from now on.
pub fn is_called(same: &str, name: &str) -> std::io::Result<()> {
    call(&names(), same, name)
}

fn call(at: &Path, same: &str, name: &str) -> std::io::Result<()> {
    use std::io::Write;
    if whose_in(at, same).as_deref() == Some(name) {
        return Ok(());
    }
    let old = match fs::read_to_string(at) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let others = (old.lines()).filter(|l| l.split_once(' ').is_some_and(|(s, _)| s != same));
    let mut text: String = others.map(|l| format!("{l}\n")).collect();
    text += &format!("{same} {name}\n");
    let new = at.with_extension("new");
    let mut f = fs::File::create(&new)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    fs::rename(&new, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("alp-cable-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(d.join("usb")).unwrap();
            Self(d)
        }

        /// A plug as the kernel shows it.
        fn plug(&self, port: &str, words: &[(&str, &str)]) {
            let d = self.0.join("usb").join(port);
            fs::create_dir_all(&d).unwrap();
            for (n, w) in words {
                fs::write(d.join(n), format!("{w}\n")).unwrap();
            }
        }

        fn phones(&self) -> Vec<Phone> {
            plugged(&self.0.join("usb")).into_values().collect()
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_phone_is_offered_only_with_its_unit_in_the_image() {
        let unit = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../image/units/alp-phone@.service"
        );
        assert_eq!(OFFERED, Path::new(unit).exists());
        if !OFFERED {
            assert!(list().is_empty());
        }
    }

    #[test]
    fn only_phones_are_found_and_a_new_plug_is_the_same_phone() {
        let d = Dir::new("find");
        let android = [
            ("idVendor", "18d1"),
            ("idProduct", "4ee1"),
            ("busnum", "1"),
            ("devnum", "7"),
            ("product", "Pixel 8/\u{202e}x"),
            ("serial", "3A.../../etc 01"),
        ];
        d.plug("1-2", &android);
        d.plug("1-2/1-2:1.0", &[("bInterfaceClass", "08")]);
        // A stick, a hub and an iPhone.
        let other = |v, p, dev| {
            [
                ("idVendor", v),
                ("idProduct", p),
                ("busnum", "1"),
                ("devnum", dev),
            ]
        };
        d.plug("1-3", &other("0781", "5583", "8"));
        d.plug("usb1", &other("1d6b", "0002", "1"));
        d.plug("2-1", &other("05ac", "12a8", "9"));
        d.plug("2-2", &other("05ac", "024f", "10"));
        // The first does not offer its files yet.
        assert_eq!(d.phones().len(), 1);
        d.plug("1-2/1-2:1.1", &[("interface", "MTP")]);
        let all = d.phones();
        assert_eq!(all.len(), 2);
        let (iphone, pixel) = (&all[0], &all[1]);
        assert!(iphone.apple && !pixel.apple);
        assert!(!pixel.name.contains(['/', '\u{202e}']), "{}", pixel.name);
        assert!(pixel.name.starts_with("Pixel 8"));
        assert_eq!(pixel.same, "phone-18d1-4ee1-3aetc01");
        assert_eq!(pixel.unit(), "alp-phone@001-007.service");
        assert!(is_plug(&pixel.plug));
        let again = android.map(|(n, w)| (n, if n == "devnum" { "12" } else { w }));
        d.plug("1-2", &again);
        let now = &d.phones()[1];
        assert_eq!(now.same, pixel.same);
        assert_ne!(now.plug, pixel.plug);
    }

    #[test]
    fn a_phone_is_read_only_when_it_is_mounted_as_it_should_be() {
        let line = |at: &str, opts: &str, kind: &str| {
            format!("36 35 0:57 / {at} {opts} shared:9 - {kind} x rw,user_id=980\n")
        };
        let at = "/run/alp/phone/001-007";
        let good = "ro,nosuid,nodev,noexec,relatime";
        assert_eq!(mounted("", at), None);
        assert_eq!(mounted(&line("/other", good, "fuse"), at), None);
        assert_eq!(mounted(&line(at, good, "fuse.ifuse"), at), Some(true));
        for bad in [
            "rw,nosuid,nodev,noexec",
            "ro,nodev,noexec",
            "ro,nosuid,nodev",
            "ro",
        ] {
            assert_eq!(mounted(&line(at, bad, "fuse"), at), Some(false), "{bad}");
        }
        assert_eq!(mounted(&line(at, good, "ext4"), at), Some(false));
        // The last one there counts.
        let two = line(at, good, "fuse") + &line(at, "rw", "fuse");
        assert_eq!(mounted(&two, at), Some(false));
    }

    #[test]
    fn a_plug_never_names_another_unit() {
        for bad in [
            "", "001-07", "001-0070", "..-....", "001_007", "a01-007", "001-00/",
        ] {
            assert!(!is_plug(bad), "{bad}");
        }
    }

    #[test]
    fn a_phone_that_shows_nothing_is_waited_for() {
        let d = Dir::new("answers");
        assert!(!answers(&d.0.join("not there")));
        let empty = d.0.join("empty");
        fs::create_dir(&empty).unwrap();
        assert!(!answers(&empty));
        fs::create_dir(empty.join("DCIM")).unwrap();
        assert!(answers(&empty));
    }

    #[test]
    fn whose_phone_it_is_is_remembered() {
        let d = Dir::new("whose");
        let at = d.0.join("cable.names");
        assert_eq!(whose_in(&at, "phone-a"), None);
        call(&at, "phone-a", "Pixel of the kitchen").unwrap();
        call(&at, "phone-b", "Tablet").unwrap();
        call(&at, "phone-a", "Pixel 8").unwrap();
        assert_eq!(whose_in(&at, "phone-a").as_deref(), Some("Pixel 8"));
        assert_eq!(whose_in(&at, "phone-b").as_deref(), Some("Tablet"));
        assert_eq!(fs::read_to_string(&at).unwrap().lines().count(), 2);
    }
}
