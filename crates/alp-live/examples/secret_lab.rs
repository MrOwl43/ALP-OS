// SPDX-License-Identifier: AGPL-3.0-or-later
//! One step with the Secret folder outside of alpd, for
//! `tests/live/secret-lab`: that script stops it, or cuts the power, in the
//! middle, and compares every file afterwards. Only for made-up files.
//!
//! The password comes from `LAB_PASSWORD`, the new one from `LAB_NEW`.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use alp_live::filelist::{self, File, Key, Kind};
use alp_live::import::{self, Facts, Meta, Places};
use alp_live::layout::{Day, Source};
use alp_live::secret::{self, Hold};
use alp_live::{archive, export, index, secret_move};

/// No dates and no cameras: every file by its own date.
struct Nothing;

impl Meta for Nothing {
    fn read(&mut self, files: &[PathBuf]) -> Option<Vec<Facts>> {
        Some(vec![Facts::default(); files.len()])
    }
}

fn settle() -> std::io::Result<()> {
    archive::settle().map_err(std::io::Error::other)
}

fn places(from: &str, secret: bool) -> Places {
    let (archive, notes, catalog, owner) = if secret {
        let n = secret::notes().join("import");
        (secret::files(), n, secret::catalog(), None)
    } else {
        (
            archive::FILES_MNT.into(),
            index::path("alp/import"),
            index::path("alp/files.catalog"),
            Some(archive::ARCHIVE_UID),
        )
    };
    Places {
        source: from.into(),
        archive,
        notes: notes.join("lab"),
        catalog,
        owner,
        settle,
        sent: import::Sent::NONE,
    }
}

fn free() -> u64 {
    index::usage(archive::FILES_MNT)
        .map_or(0, |(size, free)| free.saturating_sub(index::reserve(size)))
}

fn take_in(from: &str, secret: bool) -> Result<(), String> {
    let p = places(from, secret);
    let no = AtomicBool::new(false);
    import::scan(&p, &[], &no, &mut |_| {}).map_err(|e| format!("{e:?}"))?;
    let source = Source::Import {
        from: "Lab".into(),
        by_cable_camera: false,
    };
    let at = import::run(
        &p,
        &source,
        &mut Nothing,
        &|| Ok(free()),
        &|_| Day::parse("2024-01-05").expect("a day"),
        &no,
        &mut |_| {},
    )
    .map_err(|e| format!("{e:?}"))?;
    println!("{at:?}");
    Ok(())
}

fn copy_out(to: &str) -> Result<(), String> {
    let root = Path::new(to);
    let files = secret::files().to_string_lossy().into_owned();
    let mut all = (0, 0);
    filelist::cataloged(&secret::catalog(), &mut |f| {
        all.0 += 1;
        all.1 += f.size;
    })
    .map_err(|e| e.to_string())?;
    let t = export::Target {
        root,
        fat32: false,
        free: &|| {
            index::usage(to)
                .map(|(_, free)| free)
                .ok_or_else(|| "free room?".into())
        },
        keep: &|| {
            std::process::Command::new("sync")
                .args(["-f", to])
                .status()
                .map_err(|e| e.to_string())
                .and_then(|s| s.success().then_some(()).ok_or("sync".into()))
        },
        done: &secret::notes().join("export").join("lab"),
    };
    let mut each = |copy: &mut dyn FnMut(export::Item) -> bool| {
        filelist::cataloged(&secret::catalog(), &mut |f| {
            for i in export::Item::of(&f, &files, &|_| None) {
                copy(i);
            }
        })
    };
    let at = export::run(&t, all, &mut each, &AtomicBool::new(false), &mut |_| {})
        .map_err(|e| format!("{e:?}"))?;
    println!("{at:?}");
    Ok(())
}

/// The archive's own files that the script chose (their name begins with an
/// `M`), and every photo of the photo service: `<id> <size> <store>
/// <name>` a line.
fn chosen(gallery: Vec<String>, say: &mut dyn FnMut(File)) -> std::io::Result<()> {
    filelist::cataloged(&index::path("alp/files.catalog"), &mut |f| {
        if f.name.starts_with('M') {
            say(f);
        }
    })?;
    for l in gallery {
        let w: Vec<&str> = l.splitn(4, ' ').collect();
        let [id, size, store, name] = w[..] else {
            continue;
        };
        say(File {
            key: Key::Gallery(id.into()),
            name: name.into(),
            kind: Kind::of(name),
            size: size.parse().unwrap_or(0),
            day: Day::parse("2024-01-05"),
            device: "Phone".into(),
            from: String::new(),
            tags: Vec::new(),
            store: Some(store.into()),
            live: None,
        });
    }
    Ok(())
}

fn wait() -> Result<(), String> {
    while secret_move::working() {
        std::thread::sleep(Duration::from_millis(20));
    }
    let v = secret_move::json();
    println!("{v}");
    match v["phase"].as_str() {
        Some("done") => Ok(()),
        _ => Err(v["error"].to_string()),
    }
}

fn step(what: &str, args: &[String]) -> Result<(), String> {
    let pw = std::env::var("LAB_PASSWORD").unwrap_or_default();
    let new = std::env::var("LAB_NEW").unwrap_or_default();
    let by = Some("lab".to_string());
    let text = |f: alp_live::fail::Fail| format!("{}: {}", f.key, f.message);
    let inside = || -> Result<Hold, String> {
        secret::open(&pw, by.clone()).map_err(text)?;
        secret::enter(by.as_deref(), false).map_err(text)
    };
    let arg = |n: usize| args.get(n).cloned().unwrap_or_default();
    match what {
        "make" => secret::create(&pw, by.clone()).map_err(text),
        "open" => inside().map(drop),
        "archive-in" => take_in(&arg(0), false),
        "in" => {
            let _way = inside()?;
            take_in(&arg(0), true)
        }
        "out" => {
            let _way = inside()?;
            copy_out(&arg(0))
        }
        "move" => {
            let list = std::fs::read_to_string(arg(0)).unwrap_or_default();
            let gallery: Vec<String> = list.lines().map(str::to_string).collect();
            secret_move::start(
                inside()?,
                Box::new(move |say| chosen(gallery.clone(), say)),
                Box::new(|| Ok(())),
            )
            .map_err(text)?;
            wait()
        }
        // Two at the same moment, and a file deleted meanwhile: only the
        // first one works.
        "twice" => {
            let (one, two, way) = (inside()?, inside()?, inside()?);
            let begin = |h| {
                secret_move::start(
                    h,
                    Box::new(|say| chosen(Vec::new(), say)),
                    Box::new(|| Ok(())),
                )
                .map_err(text)
            };
            let first = begin(one);
            let second = begin(two);
            let third = secret::remove(&way, Path::new("Cameras/x.jpg")).map_err(text);
            println!("{first:?} {second:?} {third:?}");
            drop(way);
            wait()
        }
        "go-on" => {
            if secret_move::go_on(inside()?, Box::new(|| Ok(()))).map_err(text)? {
                wait()
            } else {
                println!("nothing waits");
                Ok(())
            }
        }
        "list-cut" => {
            alp_live::importjob::list_cut(Some(inside()?));
            // Its marks go when it is done.
            let n = secret::notes();
            let marks = [n.join("files.relist"), n.join("import/lab/into")];
            while marks.iter().any(|m| m.exists()) {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(())
        }
        "password" => secret::change(&pw, &new).map_err(text),
        "delete" => {
            secret::delete().map_err(text)?;
            // Its files go beside.
            while secret::json(None)["clearing"] == true {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(100));
            while secret::json(None)["clearing"] == true {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(())
        }
        "tidy" => {
            secret::tidy();
            std::thread::sleep(Duration::from_secs(1));
            Ok(())
        }
        "state" => {
            println!("{}", secret::json(None));
            Ok(())
        }
        // Open, and stay so until it is stopped: the script looks inside.
        "stay" => {
            let _way = inside()?;
            println!("open");
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        _ => {
            Err("make, open, stay, archive-in, in, out, move, go-on, password, delete, tidy".into())
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((what, rest)) = args.split_first() else {
        std::process::exit(2);
    };
    // As alpd at its start: one that is still open from before is closed.
    if let Err(e) = secret::shut() {
        eprintln!("{e}");
        std::process::exit(3);
    }
    let r = step(what, rest);
    let shut = secret::shut();
    if let Err(e) = r.and(shut) {
        eprintln!("{what}: {e}");
        std::process::exit(1);
    }
}
