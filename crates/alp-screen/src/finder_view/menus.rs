// SPDX-License-Identifier: AGPL-3.0-or-later
//! The finder's menus (demo 0.70): what can be done with what is chosen, and
//! with the page itself. Only what this archive can do is in them.

use super::pick::Count;
use super::{File, Folder, Order, Source, State, Total, View, files};
use crate::files_view::FileType;
use crate::i18n::Texts;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    OpenFolder,
    /// A file on the whole screen.
    Open,
    Preview,
    Select,
    Deselect,
    Favourite(bool),
    Wallpaper,
    Tag,
    Move,
    Rename,
    Details,
    Export,
    Archive(bool),
    /// Into the Secret folder.
    Hide,
    Copy,
    Paste,
    NewFolder,
    Trash,
    Restore,
    /// For good, out of the recycle bin or the Secret folder.
    Delete,
    SelectAll,
    Show(View),
    SortMenu,
    Sort(Order),
    Down(bool),
    Pane,
    Words,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub act: Act,
    pub icon: &'static str,
    pub words: String,
    pub keys: &'static str,
    pub on: bool,
    pub red: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Title(String),
    Line,
    Item(Item),
}

/// What is known of the choice a menu is for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chosen {
    pub files: u64,
    /// How many of them are pictures, favourites and in the Archive.
    pub pictures: u64,
    pub favourites: u64,
    pub archived: u64,
    /// Chosen only in a folder they were pasted into.
    pub copies: u64,
    /// One folder and nothing else.
    pub folder: bool,
    /// The person made that folder.
    pub own: bool,
    /// One file and nothing else: its kind.
    pub file: Option<FileType>,
    /// Import and Export: all of it is on the list already.
    pub ticked: bool,
}

/// The one file or folder that is marked, while nothing is ticked.
#[derive(Debug, Clone, Copy)]
pub enum One<'a> {
    File(&'a File),
    Folder(&'a Folder),
}

/// How much is chosen: the marked one, else what alpd counted.
pub fn total(one: Option<One>, count: &Count) -> Total {
    match one {
        Some(One::File(f)) => {
            let mut kinds = [0; 4];
            kinds[f.kind as usize] = 1;
            Total {
                files: 1,
                bytes: f.bytes,
                kinds,
            }
        }
        Some(One::Folder(f)) => Total {
            files: f.files,
            bytes: f.bytes,
            kinds: count.total.kinds,
        },
        None => count.total,
    }
}

impl Chosen {
    /// `ticked`: the marked one is on the list of Import or Export.
    pub fn of(one: Option<One>, count: &Count, ticked: bool) -> Self {
        let total = total(one, count);
        let mut c = Chosen {
            files: total.files,
            pictures: total.kinds[0] + total.kinds[1],
            favourites: count.favourites,
            archived: count.archived,
            copies: count.copies,
            ticked,
            ..Chosen::default()
        };
        match one {
            Some(One::File(f)) => {
                c.file = Some(f.kind);
                c.favourites = f.favourite.into();
                c.archived = f.archived.into();
                c.copies = f.copy.into();
            }
            Some(One::Folder(f)) => (c.folder, c.own) = (true, f.own),
            None => {}
        }
        c
    }
}

fn item(act: Act, icon: &'static str, words: String) -> Item {
    Item {
        act,
        icon,
        words,
        keys: "",
        on: true,
        red: false,
    }
}

impl Item {
    fn keys(mut self, k: &'static str) -> Self {
        self.keys = k;
        self
    }
    fn when(mut self, on: bool) -> Self {
        self.on = on;
        self
    }
    fn red(mut self) -> Self {
        self.red = true;
        self
    }
}

/// The menu of what is chosen. `picking`: Select is on; `look_only`: the
/// Secret folder can be read and nothing else.
pub fn of_files(t: &Texts, s: &State, c: &Chosen, picking: bool, look_only: bool) -> Vec<Entry> {
    let t2 = |k: &str| t.t(k);
    let some = c.files > 0;
    let mut v: Vec<Entry> = Vec::new();
    if !s.source.cart() {
        v.push(Entry::Title(files(t, c.files)));
    }
    if c.folder {
        v.push(Entry::Item(
            item(Act::OpenFolder, "folder", t2("files3.do.open")).keys("Enter"),
        ));
    } else {
        let one = c.file.is_some();
        if !s.in_bin() {
            v.push(Entry::Item(
                item(Act::Open, "expand", t2("files3.do.open"))
                    .keys("Enter")
                    .when(one),
            ));
        }
        v.push(Entry::Item(
            item(Act::Preview, "eye", t2("files3.preview"))
                .keys("Space")
                .when(one),
        ));
    }
    let select = item(Act::Select, "check", t2("files3.do.select"));
    if s.source.cart() {
        v.push(Entry::Line);
        v.push(Entry::Item(if c.ticked {
            item(
                Act::Deselect,
                "check",
                t.fill("files3.do.deselect", &[("what", &files(t, c.files))]),
            )
        } else {
            select
        }));
        return v;
    }
    if !picking {
        v.push(Entry::Item(select));
    }
    if s.in_bin() {
        v.push(Entry::Item(
            item(Act::Restore, "restore", t2("files3.bin.restore")).when(some),
        ));
        v.push(Entry::Line);
        v.push(Entry::Item(
            item(Act::Delete, "bin", t2("files3.do.delete_now"))
                .keys("Delete")
                .when(some)
                .red(),
        ));
        return v;
    }
    if s.source == Source::Secret {
        v.push(Entry::Line);
        v.push(Entry::Item(
            item(Act::Export, "export", t2("files3.do.export")).when(some),
        ));
        if !look_only {
            v.push(Entry::Item(
                item(Act::Delete, "bin", t2("secret.remove"))
                    .keys("Delete")
                    .when(c.file.is_some())
                    .red(),
            ));
        }
        return v;
    }
    let all = |n: u64| some && n == c.files;
    let fav = all(c.favourites);
    v.push(Entry::Item(
        item(
            Act::Favourite(!fav),
            "star",
            t2(if fav {
                "files3.fav.remove"
            } else {
                "files3.fav.add"
            }),
        )
        .when(some),
    ));
    if c.file == Some(FileType::Photo) {
        v.push(Entry::Item(item(
            Act::Wallpaper,
            "wallpaper",
            t2("files3.do.wallpaper"),
        )));
    }
    v.push(Entry::Line);
    v.push(Entry::Item(
        item(Act::Tag, "tag", t2("files3.do.tag")).when(some),
    ));
    v.push(Entry::Item(
        item(Act::Move, "phone", t2("files3.do.move")).when(all(c.pictures)),
    ));
    v.push(Entry::Item(
        item(Act::Copy, "copy", t2("files3.do.copy"))
            .keys("Ctrl+C")
            .when(some),
    ));
    if let Some(k) = c.file {
        v.push(Entry::Item(item(
            Act::Rename,
            "edit",
            t2("files3.do.rename"),
        )));
        if matches!(k, FileType::Photo | FileType::Video) {
            v.push(Entry::Item(item(
                Act::Details,
                "info",
                t2("files3.do.details"),
            )));
        }
    }
    v.push(Entry::Item(
        item(Act::Export, "export", t2("files3.do.export")).when(some),
    ));
    v.push(Entry::Line);
    let archived = all(c.archived);
    v.push(Entry::Item(
        item(
            Act::Archive(!archived),
            "archive",
            t2(if archived {
                "files3.archive.remove"
            } else {
                "files3.archive.add"
            }),
        )
        .when(some),
    ));
    v.push(Entry::Item(
        item(Act::Hide, "lock", t2("files3.do.hide")).when(some),
    ));
    v.push(Entry::Item(
        item(Act::Trash, "bin", t2(trash_key(c)))
            .keys("Delete")
            .when(some || c.own)
            .red(),
    ));
    v
}

/// What deleting the choice does: only files that stand here for the first
/// time go into the recycle bin.
fn trash_key(c: &Chosen) -> &'static str {
    match c {
        c if c.own && c.copies == c.files => "files3.do.delete_folder",
        c if c.files > 0 && c.copies == c.files => "files3.do.take_out",
        _ => "files3.do.trash",
    }
}

/// How the page is, for its menu.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Page {
    /// Select is on.
    pub picking: bool,
    /// The information, or the list of what is chosen, shows beside it.
    pub pane: bool,
    /// The tools say their names; `None`: they have no room to.
    pub words: Option<bool>,
    /// Files were copied: how many.
    pub copied: Option<u64>,
}

/// The menu of the page itself.
pub fn of_page(t: &Texts, s: &State, p: Page) -> Vec<Entry> {
    let (picking, pane, words) = (p.picking, p.pane, p.words);
    let mut v = Vec::new();
    if s.source == Source::Files && !s.in_bin() {
        let takes = s.takes();
        v.push(Entry::Item(
            item(Act::NewFolder, "newfolder", t.t("files3.do.new_folder")).when(takes),
        ));
        let paste = match p.copied {
            Some(n) => t.fill("files3.do.paste.n", &[("what", &files(t, n))]),
            None => t.t("files3.do.paste"),
        };
        v.push(Entry::Item(
            item(Act::Paste, "copy", paste)
                .keys("Ctrl+V")
                .when(takes && p.copied.is_some()),
        ));
        v.push(Entry::Line);
    }
    if !picking {
        v.push(Entry::Item(item(
            Act::Select,
            "check",
            t.t("files3.do.select"),
        )));
    }
    v.push(Entry::Item(
        item(Act::SelectAll, "all", t.t("files3.do.all")).keys("Ctrl+A"),
    ));
    v.push(Entry::Item(
        item(
            Act::Show(View::Gallery),
            "gallery",
            t.t("files3.as.gallery"),
        )
        .when(s.view != View::Gallery),
    ));
    v.push(Entry::Item(
        item(Act::Show(View::Folders), "folder", t.t("files3.as.folders"))
            .when(s.view != View::Folders),
    ));
    v.push(Entry::Item(item(
        Act::SortMenu,
        "down",
        t.t("files3.do.sort"),
    )));
    v.push(Entry::Line);
    v.push(Entry::Item(item(
        Act::Pane,
        if s.source.cart() { "list" } else { "info" },
        t.t(pane_key(s.source, pane)),
    )));
    if let Some(on) = words.filter(|_| s.source.cart()) {
        v.push(Entry::Item(item(Act::Words, "text", t.t(words_key(on)))));
    }
    v
}

/// "Hide info", "Show list"…
pub fn pane_key(s: Source, on: bool) -> &'static str {
    match (s.cart(), on) {
        (true, true) => "files3.list.hide",
        (true, false) => "files3.list.show",
        (false, true) => "files3.info.hide",
        (false, false) => "files3.info.show",
    }
}

pub fn words_key(on: bool) -> &'static str {
    if on {
        "files3.text.hide"
    } else {
        "files3.text.show"
    }
}

pub fn of_order(t: &Texts, s: &State) -> Vec<Entry> {
    let tick = |on: bool| if on { "check" } else { "" };
    let mut v: Vec<Entry> = (Order::ALL.iter())
        .map(|o| Entry::Item(item(Act::Sort(*o), tick(s.order == *o), t.t(o.key()))))
        .collect();
    v.push(Entry::Line);
    for down in [true, false] {
        v.push(Entry::Item(item(
            Act::Down(down),
            tick(s.down == down),
            t.t(s.order.way(down)),
        )));
    }
    v
}

/// Every text key of this part (checked against en.json).
pub const KEYS: &[&str] = &[
    "files3.archive.add",
    "files3.archive.remove",
    "files3.as.folders",
    "files3.as.gallery",
    "files3.bin.restore",
    "files3.do.all",
    "files3.do.copy",
    "files3.do.delete_folder",
    "files3.do.delete_now",
    "files3.do.deselect",
    "files3.do.details",
    "files3.do.export",
    "files3.do.hide",
    "files3.do.move",
    "files3.do.new_folder",
    "files3.do.open",
    "files3.do.paste",
    "files3.do.paste.n",
    "files3.do.rename",
    "files3.do.select",
    "files3.do.sort",
    "files3.do.tag",
    "files3.do.take_out",
    "files3.do.trash",
    "files3.do.wallpaper",
    "files3.fav.add",
    "files3.fav.remove",
    "files3.info.hide",
    "files3.info.show",
    "files3.list.hide",
    "files3.list.show",
    "files3.preview",
    "files3.text.hide",
    "files3.text.show",
    "secret.remove",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn acts(v: &[Entry]) -> Vec<(Act, bool)> {
        (v.iter())
            .filter_map(|e| match e {
                Entry::Item(i) => Some((i.act, i.on)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn what_can_be_done_fits_what_is_chosen() {
        let t = super::super::tests::texts();
        let mut s = State::new(Source::Files);
        let photo = Chosen {
            files: 1,
            pictures: 1,
            file: Some(FileType::Photo),
            ..Chosen::default()
        };
        let m = of_files(&t, &s, &photo, false, false);
        let a = acts(&m);
        for x in [
            Act::Open,
            Act::Select,
            Act::Favourite(true),
            Act::Wallpaper,
            Act::Move,
            Act::Rename,
            Act::Archive(true),
            Act::Trash,
        ] {
            assert!(a.contains(&(x, true)), "{x:?}");
        }
        let Entry::Item(last) = m.last().unwrap() else {
            panic!()
        };
        assert!(last.red && last.keys == "Delete");
        // Many: some are no pictures, all are favourites.
        let many = Chosen {
            files: 3,
            pictures: 2,
            favourites: 3,
            ..Chosen::default()
        };
        let a = acts(&of_files(&t, &s, &many, true, false));
        assert!(a.contains(&(Act::Favourite(false), true)));
        assert!(a.contains(&(Act::Move, false)) && a.contains(&(Act::Open, false)));
        assert!(!a.iter().any(|x| matches!(x.0, Act::Rename | Act::Select)));
        // Nothing: nothing to do with it.
        let none = acts(&of_files(&t, &s, &Chosen::default(), false, false));
        assert!(none.iter().all(|(a, on)| !on || *a == Act::Select));
        s.place = super::super::BIN.into();
        let a = acts(&of_files(&t, &s, &many, false, false));
        assert!(a.contains(&(Act::Restore, true)) && a.contains(&(Act::Delete, true)));
        assert!(!a.iter().any(|x| x.0 == Act::Trash));
        // Nothing goes from there, or from a disk, into the Secret folder.
        for source in [Source::Import, Source::Export, Source::SecretOut] {
            let s = State::new(source);
            let a = acts(&of_files(&t, &s, &many, false, false));
            assert!(!a.iter().any(|x| x.0 == Act::Hide), "{source:?}");
        }
        assert!(!a.iter().any(|x| x.0 == Act::Hide));
        // A file of the bin is only looked at, as in the demo.
        let a = acts(&of_files(&t, &s, &photo, false, false));
        assert!(a.contains(&(Act::Preview, true)));
        assert!(!a.iter().any(|x| x.0 == Act::Open));
    }

    #[test]
    fn what_is_marked_says_for_itself_what_it_is() {
        let f = File::read(
            &serde_json::json!({"id": "1", "name": "a.mp4", "kind": "video",
            "size_bytes": 7, "day": "2026-12-12", "key": {"gallery": "1"}, "favourite": true}),
        )
        .unwrap();
        // What was counted before is of another choice.
        let old = Count {
            total: Total {
                files: 9,
                bytes: 90,
                kinds: [4, 0, 5, 0],
            },
            archived: 9,
            ..Count::default()
        };
        let c = Chosen::of(Some(One::File(&f)), &old, false);
        assert_eq!(
            (c.files, c.pictures, c.favourites, c.archived),
            (1, 1, 1, 0)
        );
        assert_eq!(c.file, Some(FileType::Video));
        let d = Folder {
            name: "Mine".into(),
            files: 4,
            bytes: 40,
            day: String::new(),
            own: true,
        };
        let count = Count {
            total: Total {
                files: 4,
                bytes: 40,
                kinds: [4, 0, 0, 0],
            },
            ..Count::default()
        };
        let c = Chosen::of(Some(One::Folder(&d)), &count, false);
        assert!(c.folder && c.own && c.pictures == 4 && c.file.is_none());
        assert_eq!(Chosen::of(None, &old, false).files, 9);
        assert_eq!(total(Some(One::Folder(&d)), &Count::default()).files, 4);
    }

    #[test]
    fn folders_and_pasted_files() {
        let t = super::super::tests::texts();
        let mut s = State::new(Source::Files);
        let page = |s: &State, copied| {
            let p = Page {
                copied,
                ..Page::default()
            };
            of_page(&t, s, p)
        };
        assert!(acts(&page(&s, None)).starts_with(&[(Act::NewFolder, true), (Act::Paste, false)]));
        let p = page(&s, Some(3));
        assert!(matches!(&p[1], Entry::Item(i) if i.on && i.words == "Paste 3 files"));
        // Favourites have no folders of their own.
        s.visit(super::super::FAVOURITES);
        let a = acts(&page(&s, Some(3)));
        assert!(a.starts_with(&[(Act::NewFolder, false), (Act::Paste, false)]));
        s.visit("device:Pixel");
        assert!(acts(&page(&s, Some(3))).contains(&(Act::Paste, true)));
        s.visit(super::super::BIN);
        assert!(!acts(&page(&s, Some(3))).iter().any(|a| a.0 == Act::Paste));
        // What deleting does is said before it is done.
        let last =
            |c: Chosen| match of_files(&t, &State::new(Source::Files), &c, false, false).pop() {
                Some(Entry::Item(i)) => (i.words, i.on),
                _ => panic!(),
            };
        let c = |files, copies, folder, own| Chosen {
            files,
            copies,
            folder,
            own,
            ..Chosen::default()
        };
        assert_eq!(last(c(2, 2, false, false)).0, "Remove from this folder");
        assert_eq!(last(c(2, 1, false, false)).0, "Move to the Recycle bin");
        assert_eq!(
            last(c(0, 0, true, true)),
            ("Delete this folder".into(), true)
        );
        assert_eq!(last(c(2, 2, true, true)).0, "Delete this folder");
        assert!(!last(c(0, 0, true, false)).1);
    }

    #[test]
    fn the_secret_folder_and_the_lists_have_less() {
        let t = super::super::tests::texts();
        let one = Chosen {
            files: 1,
            pictures: 1,
            file: Some(FileType::Video),
            ..Chosen::default()
        };
        let s = State::new(Source::Secret);
        let a = acts(&of_files(&t, &s, &one, false, true));
        assert!(!a.iter().any(|x| x.0 == Act::Delete), "only to look at");
        assert!(acts(&of_files(&t, &s, &one, false, false)).contains(&(Act::Delete, true)));
        let s = State::new(Source::Import);
        let dir = Chosen {
            files: 44,
            folder: true,
            ticked: true,
            ..Chosen::default()
        };
        let m = of_files(&t, &s, &dir, true, false);
        assert_eq!(acts(&m), [(Act::OpenFolder, true), (Act::Deselect, true)]);
        assert!(matches!(&m[2], Entry::Item(i) if i.words == "Deselect 44 files"));
        let p = acts(&of_page(
            &t,
            &s,
            Page {
                pane: true,
                words: Some(true),
                ..Page::default()
            },
        ));
        assert!(p.contains(&(Act::Show(View::Folders), false)) && p.contains(&(Act::Words, true)));
        let o = of_order(&t, &s);
        assert!(matches!(&o[0], Entry::Item(i) if i.icon == "check" && i.words == "Date"));
        assert!(matches!(&o[5], Entry::Item(i) if i.icon == "check" && i.words == "Newest first"));
    }
}
