// SPDX-License-Identifier: AGPL-3.0-or-later
//! The finder's side menu: the places of the archive, and what the person
//! made of it (what it shows, the colours of devices and tags, tags without a
//! file yet, the size of the pictures). Those are only about this screen, so
//! the screen keeps them itself, next to its other choices.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{ALL, ARCHIVE, BEST, BIN, FAVOURITES, LARGEST, SMALLEST, Source, words};
use crate::i18n::Texts;

/// The Secret folder's entry; it is no place of alpd's list.
pub const SECRET: &str = "secret";

/// The colours to choose from: a device's icon takes all but the last.
pub const COLOURS: [(&str, &str); 7] = [
    ("", "files3.colour.ink"),
    ("#62a0ea", "files3.colour.blue"),
    ("#57e389", "files3.colour.green"),
    ("#ffa348", "files3.colour.orange"),
    ("#f66151", "files3.colour.red"),
    ("#dc8add", "files3.colour.purple"),
    ("#f5c211", "files3.colour.yellow"),
];
pub const DEVICE_COLOURS: usize = 6;

/// Letters of a tag (alpd takes no longer name).
pub const TAG_MOST: usize = 30;
/// Entries of each kind this screen remembers.
const MOST: usize = 500;

/// A device alpd knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    /// `phone`, `camera`, `action`, `computer`, `other`.
    pub kind: String,
    pub files: u64,
    pub photos: u64,
}

/// What alpd offers for the side menu (`files/places`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offer {
    pub devices: Vec<Device>,
    pub tags: Vec<String>,
    /// Where photos can be moved to.
    pub phones: Vec<String>,
    /// Smart search can find the best backgrounds.
    pub best: bool,
}

impl Offer {
    pub fn read(v: &Value) -> Self {
        let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        Offer {
            devices: (v["devices"].as_array().into_iter().flatten())
                .map(|d| Device {
                    name: text(d, "name"),
                    kind: text(d, "kind"),
                    files: d["files"].as_u64().unwrap_or(0),
                    photos: d["photos"].as_u64().unwrap_or(0),
                })
                .filter(|d| !d.name.is_empty())
                .collect(),
            tags: words(&v["tags"]),
            phones: words(&v["phones"]),
            best: v["best"] == true,
        }
    }
}

/// What this screen remembers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Menu {
    /// Places taken out of the menu. Everything stays under All files.
    pub hidden: BTreeSet<String>,
    pub device_colours: BTreeMap<String, String>,
    pub tag_colours: BTreeMap<String, String>,
    /// Tags made here that no file has yet.
    pub tags: BTreeSet<String>,
    /// The height of a picture.
    pub size: Option<i32>,
}

/// Why a tag cannot have this name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadTag {
    Empty,
    Taken,
}

impl Menu {
    pub fn parse(text: &str) -> Self {
        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let some = |v: &Value| -> BTreeSet<String> {
            (words(v).into_iter())
                .filter(|w| w.len() <= 300)
                .take(MOST)
                .collect()
        };
        let colours = |v: &Value| -> BTreeMap<String, String> {
            (v.as_object().into_iter().flatten())
                .filter_map(|(k, c)| Some((k.clone(), c.as_str()?.to_string())))
                .filter(|(k, c)| k.len() <= 300 && COLOURS.iter().any(|x| x.0 == c))
                .take(MOST)
                .collect()
        };
        Menu {
            hidden: some(&v["hidden"]),
            device_colours: colours(&v["device_colours"]),
            tag_colours: colours(&v["tag_colours"]),
            tags: some(&v["tags"]),
            size: v["size"]
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .map(|n| n.clamp(SMALLEST, LARGEST)),
        }
    }

    pub fn to_text(&self) -> String {
        json!({"hidden": self.hidden, "device_colours": self.device_colours,
            "tag_colours": self.tag_colours, "tags": self.tags, "size": self.size})
        .to_string()
    }

    /// The file next to `prefs` (`set::prefs_path`).
    pub fn path(prefs: &Path) -> PathBuf {
        prefs.with_file_name("files-menu.json")
    }

    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .filter(|t| t.len() <= 256 * 1024)
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    /// Best effort: a screen that cannot write keeps it until it restarts.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        // Beside it first: a power cut must not leave half a file, which
        // reads as a menu without colours and tags.
        let new = path.with_extension("new");
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&new)?;
            f.write_all(self.to_text().as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&new, path)
    }

    /// Hidden now shown, shown now hidden.
    pub fn flip(&mut self, place: &str) {
        if !self.hidden.remove(place) {
            self.hidden.insert(place.into());
        }
    }

    /// Every tag a file has, or that was made here.
    pub fn tag_names(&self, o: &Offer) -> Vec<String> {
        let mut v: Vec<String> = o.tags.iter().chain(&self.tags).cloned().collect();
        v.sort_by_key(|t| (t.to_lowercase(), t.clone()));
        v.dedup();
        v
    }

    /// The name for a tag that is made (`old` is `None`) or renamed.
    pub fn good_tag(&self, o: &Offer, old: Option<&str>, new: &str) -> Result<String, BadTag> {
        let new = new.trim();
        if new.is_empty() {
            return Err(BadTag::Empty);
        }
        let taken = (self.tag_names(o).iter())
            .any(|t| Some(t.as_str()) != old && t.to_lowercase() == new.to_lowercase());
        if taken {
            return Err(BadTag::Taken);
        }
        Ok(new.chars().take(TAG_MOST).collect())
    }

    pub fn tag_renamed(&mut self, old: &str, new: &str) {
        if let Some(c) = self.tag_colours.remove(old) {
            self.tag_colours.insert(new.into(), c);
        }
        if self.tags.remove(old) {
            self.tags.insert(new.into());
        }
        if self.hidden.remove(&format!("tag:{old}")) {
            self.hidden.insert(format!("tag:{new}"));
        }
    }

    pub fn colour(&self, place: &str) -> Option<&str> {
        match place.split_once(':') {
            Some(("device", d)) => self.device_colours.get(d),
            Some(("tag", x)) => self.tag_colours.get(x),
            _ => None,
        }
        .map(String::as_str)
        .filter(|c| !c.is_empty())
    }

    pub fn set_colour(&mut self, place: &str, colour: &str) {
        match place.split_once(':') {
            Some(("device", d)) => self.device_colours.insert(d.into(), colour.into()),
            Some(("tag", x)) => self.tag_colours.insert(x.into(), colour.into()),
            _ => None,
        };
    }
}

/// An entry of the side menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// A word of alpd's places, or [`SECRET`].
    pub place: String,
    pub icon: &'static str,
    pub words: String,
    pub colour: Option<String>,
}

/// A group of entries under a heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub title: &'static str,
    pub entries: Vec<Entry>,
}

fn device_icon(d: &Device) -> &'static str {
    match d.kind.as_str() {
        "phone" => "phone",
        "computer" => "laptop",
        "camera" | "action" => "camera",
        _ => "folder",
    }
}

/// Everything the side menu can show, group by group: favourites, devices,
/// tags, and what stands at its lower end.
pub fn everything(t: &Texts, o: &Offer, m: &Menu) -> [Group; 4] {
    let entry = |place: String, icon, words: String| Entry {
        colour: m.colour(&place).map(str::to_string),
        place,
        icon,
        words,
    };
    let own = |place: &str, icon, key: &str| entry(place.into(), icon, t.t(key));
    let mut first = vec![
        own(ALL, "all", "files3.all"),
        own(FAVOURITES, "star", "files3.favourites"),
        own("kind:photo", "picture", "files3.photos"),
        own("kind:video", "video", "files3.videos"),
        own("kind:document", "document", "files3.documents"),
    ];
    if o.best {
        first.push(own(BEST, "wallpaper", "files3.best"));
    }
    [
        Group {
            title: "files3.favourites",
            entries: first,
        },
        Group {
            title: "files3.devices",
            entries: (o.devices.iter())
                .map(|d| entry(format!("device:{}", d.name), device_icon(d), d.name.clone()))
                .collect(),
        },
        Group {
            title: "files3.tags",
            entries: (m.tag_names(o).into_iter())
                .map(|x| entry(format!("tag:{x}"), "tag", x))
                .collect(),
        },
        Group {
            title: "files3.more_places",
            entries: vec![
                own(ARCHIVE, "archive", "files3.archive"),
                own(BIN, "bin", "files3.bin"),
                // Always the last one.
                own(SECRET, "lock", "files3.secret"),
            ],
        },
    ]
}

/// "All files" and "Favourites" always stay.
pub fn fixed(place: &str) -> bool {
    place == ALL || place == FAVOURITES
}

/// The side menu as the person keeps it. To choose from the archive for a
/// copy or a picture, the Secret folder and the recycle bin are no places.
pub fn side(t: &Texts, o: &Offer, m: &Menu, source: Source) -> [Group; 4] {
    let mut g = everything(t, o, m);
    for g in &mut g {
        g.entries.retain(|e| {
            (fixed(&e.place) || !m.hidden.contains(&e.place))
                && (source == Source::Files || (e.place != SECRET && e.place != BIN))
                && (source != Source::Photo || !(e.place.starts_with("kind:") || e.place == BEST))
        });
    }
    if source == Source::Photo {
        // The chooser of the demo: folders, and nothing of the Archive.
        if let Some(e) = g[0].entries.iter_mut().find(|e| e.place == ALL) {
            (e.words, e.icon) = (t.t("files3.choose.all"), "alp:pics");
        }
        g[1].title = "files3.folders";
        let none = |e: &Entry| {
            let of = |d: &Device| e.place.strip_prefix("device:") == Some(&d.name);
            o.devices.iter().any(|d| of(d) && d.photos == 0)
        };
        g[1].entries.retain(|e| !none(e));
        g[1].entries.iter_mut().for_each(|e| e.icon = "alp:folder");
        g[3].entries.clear();
    } else if source != Source::Files {
        // What was hidden there can still be chosen here.
        let all = everything(t, o, m);
        g[3].entries = (all.into_iter().flat_map(|g| g.entries))
            .filter(|e| e.place == ARCHIVE)
            .collect();
    }
    g
}

/// Every text key of this part (checked against en.json).
pub const KEYS: &[&str] = &[
    "files3.colour.blue",
    "files3.colour.green",
    "files3.colour.ink",
    "files3.colour.orange",
    "files3.colour.purple",
    "files3.colour.red",
    "files3.colour.yellow",
    "files3.devices",
    "files3.documents",
    "files3.more_places",
    "files3.photos",
    "files3.tags",
    "files3.videos",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> Offer {
        Offer::read(
            &json!({"devices": [{"name": "Pixel", "kind": "phone", "files": 16, "photos": 9},
            {"name": "Canon EOS", "kind": "camera", "files": 3, "photos": 3}, {"name": "", "kind": "phone"}],
            "tags": ["Family"], "phones": ["Pixel"]}),
        )
    }

    #[test]
    fn the_menu_shows_what_the_person_left_in_it() {
        let t = super::super::tests::texts();
        let (o, mut m) = (offer(), Menu::default());
        let places = |m: &Menu, s| -> Vec<String> {
            (side(&t, &o, m, s).into_iter().flat_map(|g| g.entries))
                .map(|e| e.place)
                .collect()
        };
        let all = places(&m, Source::Files);
        assert_eq!(all.len(), 5 + 2 + 1 + 3);
        assert_eq!(all[all.len() - 3..], ["archive", "bin", "secret"]);
        assert!(all.contains(&"device:Pixel".into()));
        m.flip("device:Pixel");
        m.flip("archive");
        m.flip(ALL);
        assert_eq!(
            places(&m, Source::Files).len(),
            all.len() - 2,
            "All files stays"
        );
        m.flip("device:Pixel");
        assert!(places(&m, Source::Files).contains(&"device:Pixel".into()));
        let export = places(&m, Source::Export);
        assert!(export.contains(&"archive".into()));
        assert!(!export.contains(&"secret".into()) && !export.contains(&"bin".into()));
    }

    #[test]
    fn best_backgrounds_need_smart_search_and_are_no_place_to_choose_from() {
        let (t, m) = (super::super::tests::texts(), Menu::default());
        let has = |o: &Offer, s| {
            side(&t, o, &m, s)[0]
                .entries
                .iter()
                .any(|e| e.place == BEST)
        };
        let mut o = offer();
        assert!(!has(&o, Source::Files));
        o.best = true;
        assert!(has(&o, Source::Files) && has(&o, Source::Export));
        assert!(!has(&o, Source::Photo));
        assert_eq!(
            side(&t, &o, &m, Source::Photo)[0].entries[0].words,
            "All photos"
        );
        assert_eq!(
            side(&t, &o, &m, Source::Files)[0].entries[0].words,
            "All files"
        );
        // Folders, tags, and nothing of the Archive, as in the demo.
        let g = side(&t, &o, &m, Source::Photo);
        assert_eq!(g[1].title, "files3.folders");
        assert!(g[1].entries.iter().all(|e| e.icon == "alp:folder"));
        // A device without photos is no place to choose from.
        o.devices[0].photos = 0;
        let n = |s| side(&t, &o, &m, s)[1].entries.len();
        assert_eq!((n(Source::Photo), n(Source::Files)), (1, 2));
        assert!(g[3].entries.is_empty());
    }

    #[test]
    fn tags_have_a_name_of_their_own_and_a_colour() {
        let (o, mut m) = (offer(), Menu::default());
        assert_eq!(m.good_tag(&o, None, "  "), Err(BadTag::Empty));
        assert_eq!(m.good_tag(&o, None, "family"), Err(BadTag::Taken));
        assert_eq!(
            m.good_tag(&o, Some("Family"), "family"),
            Ok("family".into())
        );
        assert_eq!(m.good_tag(&o, None, " Work "), Ok("Work".into()));
        assert_eq!(
            m.good_tag(&o, None, &"x".repeat(99)).unwrap().len(),
            TAG_MOST
        );
        m.tags.insert("Work".into());
        m.set_colour("tag:Work", "#f5c211");
        m.flip("tag:Work");
        m.tag_renamed("Work", "Job");
        assert_eq!(m.colour("tag:Job"), Some("#f5c211"));
        assert!(m.tags.contains("Job") && m.hidden.contains("tag:Job"));
        let t = super::super::tests::texts();
        let tags: Vec<_> = everything(&t, &o, &m)[2]
            .entries
            .iter()
            .map(|e| e.words.clone())
            .collect();
        assert_eq!(tags, ["Family", "Job"]);
    }

    #[test]
    fn what_the_screen_remembers_comes_back() {
        let mut m = Menu::default();
        m.flip("bin");
        m.set_colour("device:Pixel", "#57e389");
        m.tags.insert("Work".into());
        m.size = Some(200);
        assert_eq!(Menu::parse(&m.to_text()), m);
        assert_eq!(Menu::parse("rubbish"), Menu::default());
        let odd = Menu::parse(r##"{"device_colours": {"a": "red; }"}, "size": 9999}"##);
        assert!(odd.device_colours.is_empty(), "only the colours on offer");
        assert_eq!(odd.size, Some(LARGEST));
    }
}
