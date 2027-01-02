// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the person chose in the finder. A choice is steps, and the last one
//! about a file decides (`alp_live::pick`): "all of this folder, without that
//! file". So the screen never holds the names of a large choice; alpd counts
//! it. What is on the page is marked at once, before alpd answers.

use std::ops::Range;

use serde_json::{Value, json};

use super::{File, Total};
use crate::i18n::Texts;

/// alpd takes this many single files and this many groups.
pub const SINGLES: usize = 3000;
pub const GROUPS: usize = 200;

#[derive(Debug, Clone, PartialEq)]
enum What {
    File(String),
    Group(Value),
}

/// A choice, for alpd.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Steps(Vec<(bool, What)>);

impl Steps {
    pub fn is_empty(&self) -> bool {
        !self.0.iter().any(|(on, _)| *on)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// `false`: that would be more than alpd takes.
    pub fn file(&mut self, id: &str, on: bool) -> bool {
        self.0
            .retain(|(_, w)| !matches!(w, What::File(f) if f == id));
        let singles = self.0.iter().filter(|s| matches!(s.1, What::File(_)));
        if singles.count() >= SINGLES {
            return false;
        }
        self.push(on, What::File(id.into()));
        true
    }

    pub fn files(&mut self, ids: &[String], on: bool) -> bool {
        let mut new = self.clone();
        let all = ids.iter().all(|id| new.file(id, on));
        if all {
            *self = new;
        }
        all
    }

    pub fn group(&mut self, g: Value, on: bool) -> bool {
        self.0
            .retain(|(_, w)| !matches!(w, What::Group(x) if *x == g));
        let groups = self.0.iter().filter(|s| matches!(s.1, What::Group(_)));
        if groups.count() >= GROUPS {
            return false;
        }
        self.push(on, What::Group(g));
        true
    }

    fn push(&mut self, on: bool, w: What) {
        // To take something out of nothing is no step.
        if on || !self.0.is_empty() {
            self.0.push((on, w));
        }
    }

    /// Steps as [`Steps::json`] gave them.
    pub fn read(v: &Value) -> Steps {
        Steps(
            (v.as_array().into_iter().flatten())
                .filter_map(|s| {
                    let w = match &s[1] {
                        Value::String(id) => What::File(id.clone()),
                        Value::Object(_) => What::Group(s[1].clone()),
                        _ => return None,
                    };
                    Some((s[0] == "+", w))
                })
                .collect(),
        )
    }

    pub fn json(&self) -> Value {
        (self.0.iter())
            .map(|(on, w)| {
                let sign = if *on { "+" } else { "-" };
                match w {
                    What::File(id) => json!([sign, id]),
                    What::Group(g) => json!([sign, g]),
                }
            })
            .collect()
    }
}

impl Steps {
    /// What was chosen elsewhere comes on top. `false`: that would be more
    /// than alpd takes; then nothing of it is taken.
    pub fn add(&mut self, other: &Steps) -> bool {
        let mut new = self.clone();
        let all = other.0.iter().all(|(on, w)| match w {
            What::File(id) => new.file(id, *on),
            What::Group(g) => new.group(g.clone(), *on),
        });
        if all {
            *self = new;
        }
        all
    }
}

/// Everything from the item `a` up to the item `b`, both with it, where
/// `folders` come first: the folders, and the places of the files.
pub fn between(a: usize, b: usize, folders: usize) -> (Range<usize>, Range<usize>) {
    let (from, to) = (a.min(b), a.max(b) + 1);
    (
        from.min(folders)..to.min(folders),
        from.max(folders) - folders..to.max(folders) - folders,
    )
}

/// What alpd said about a choice (`files/chosen`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Count {
    pub total: Total,
    pub favourites: u64,
    pub archived: u64,
    /// Files chosen only in a folder they were pasted into.
    pub copies: u64,
    pub lines: Vec<Line>,
    /// Lines that are not listed.
    pub more: u64,
}

impl Count {
    pub fn read(v: &Value) -> Self {
        Count {
            total: Total::read(v),
            favourites: v["favourites"].as_u64().unwrap_or(0),
            archived: v["archived"].as_u64().unwrap_or(0),
            copies: v["copies"].as_u64().unwrap_or(0),
            lines: Line::read(&v["lines"]),
            more: v["more_lines"].as_u64().unwrap_or(0),
        }
    }
}

/// What a step since the page was asked for means for what is on it.
#[derive(Debug, Clone, PartialEq)]
enum Touch {
    /// Everything of the list.
    All,
    /// The files from one place of the list up to another.
    Files(Range<usize>),
    One(String),
    Folder(String),
    /// Everything that is chosen is of this list and nothing else is on it.
    Nothing,
}

/// The marks on one list, kept up while alpd still counts.
#[derive(Debug, Clone, Default)]
pub struct Marks {
    touched: Vec<(bool, Touch)>,
    /// Chosen files in each folder and day, as alpd counted them last.
    folders: Vec<u64>,
    days: Vec<u64>,
}

/// How much of a folder or a day is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Part {
    #[default]
    None,
    Some,
    All,
}

impl Part {
    pub fn of(on: u64, all: u64) -> Self {
        match on {
            0 => Self::None,
            n if n >= all => Self::All,
            _ => Self::Some,
        }
    }
}

impl Marks {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Nothing is chosen any more.
    pub fn none(&mut self) {
        self.clear();
        self.touched.push((false, Touch::Nothing));
    }

    pub fn all(&mut self, on: bool) {
        self.clear();
        self.touched.push((on, Touch::All));
    }

    pub fn one(&mut self, id: &str, on: bool) {
        self.touched
            .retain(|(_, t)| !matches!(t, Touch::One(x) if x == id));
        self.touched.push((on, Touch::One(id.into())));
    }

    pub fn files(&mut self, r: Range<usize>, on: bool) {
        self.touched.push((on, Touch::Files(r)));
    }

    pub fn folder(&mut self, name: &str, on: bool) {
        self.touched
            .retain(|(_, t)| !matches!(t, Touch::Folder(x) if x == name));
        self.touched.push((on, Touch::Folder(name.into())));
    }

    /// alpd's count of the list (`files/chosen`), for what was touched up to
    /// then.
    pub fn counted(&mut self, v: &Value) {
        let read = |k: &str| {
            (v[k].as_array().into_iter().flatten())
                .map(|n| n.as_u64().unwrap_or(0))
                .collect()
        };
        (self.folders, self.days) = (read("folders"), read("days"));
        self.touched.retain(|(_, t)| !matches!(t, Touch::Folder(_)));
    }

    /// Is the file at place `n` of the list chosen? `f`: as alpd gave it.
    pub fn file(&self, n: usize, f: &File) -> bool {
        (self.touched.iter().rev())
            .find_map(|(on, t)| match t {
                Touch::All | Touch::Nothing => Some(*on),
                Touch::Files(r) => r.contains(&n).then_some(*on),
                Touch::One(id) => (*id == f.id).then_some(*on),
                Touch::Folder(_) => None,
            })
            .unwrap_or(f.on)
    }

    /// How much of the folder at place `n` is chosen.
    pub fn of_folder(&self, n: usize, name: &str, files: u64) -> Part {
        let whole = |on: bool| if on { Part::All } else { Part::None };
        let said = (self.touched.iter().rev()).find_map(|(on, t)| match t {
            Touch::All | Touch::Nothing => Some((*on, true)),
            Touch::Folder(x) => (x == name).then_some((*on, false)),
            _ => None,
        });
        let counted = self.folders.get(n).copied();
        match (said, counted) {
            (Some((on, false)), _) => whole(on),
            // A count came after it.
            (Some((_, true)) | None, Some(c)) => Part::of(c, files),
            (Some((on, true)), None) => whole(on),
            (None, None) => Part::None,
        }
    }

    /// How much of the days `days` of the gallery is chosen; `all`: their
    /// pictures, which stand from place `from` on.
    pub fn of_days(&self, days: Range<usize>, from: usize, all: usize) -> Part {
        let said = (self.touched.iter().rev()).find_map(|(on, t)| match t {
            Touch::All | Touch::Nothing => Some(*on),
            Touch::Files(r) if r.start <= from && from + all <= r.end => Some(*on),
            _ => None,
        });
        match (said, self.days.get(days)) {
            (_, Some(c)) => Part::of(c.iter().sum(), all as u64),
            (Some(true), None) => Part::All,
            _ => Part::None,
        }
    }
}

/// One line of the list beside Import and Export: a folder that is chosen as
/// a whole, or one file.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub folder: Vec<String>,
    pub files: u64,
    pub bytes: u64,
    pub file: Option<File>,
}

impl Line {
    pub fn read(v: &Value) -> Vec<Line> {
        (v.as_array().into_iter().flatten())
            .map(|l| Line {
                folder: super::words(&l["folder"]),
                files: l["files"].as_u64().unwrap_or(0),
                bytes: l["bytes"].as_u64().unwrap_or(0),
                file: File::read(&l["file"]),
            })
            .collect()
    }

    pub fn name(&self, t: &Texts) -> String {
        match &self.file {
            Some(f) => f.name.clone(),
            None => self
                .folder
                .last()
                .cloned()
                .unwrap_or_else(|| t.t("import3.whole")),
        }
    }

    /// "16 files · 233 MB", a single file only its size.
    pub fn sub(&self, t: &Texts) -> String {
        match &self.file {
            Some(f) => super::size(f.bytes),
            None => super::Total {
                files: self.files,
                bytes: self.bytes,
                ..Default::default()
            }
            .words(t),
        }
    }

    /// The way to it, for the tooltip.
    pub fn way(&self, t: &Texts) -> String {
        let mut w = self.folder.clone();
        if self.file.is_some() || w.is_empty() {
            w.push(self.name(t));
        }
        w.join(" › ")
    }
}

/// Every text key of this part (checked against en.json).
pub const KEYS: &[&str] = &["import3.whole"];

#[cfg(test)]
mod tests {
    use super::*;

    fn file(id: &str, on: bool) -> File {
        File::read(&json!({"id": id, "name": id, "on": on})).unwrap()
    }

    #[test]
    fn steps_stay_few_and_the_last_word_counts() {
        let mut s = Steps::default();
        assert!(s.file("a", false) && s.is_empty(), "nothing out of nothing");
        assert_eq!(s.json(), json!([]));
        s.group(json!({"path": ["Pixel"]}), true);
        for _ in 0..5 {
            s.file("a", false);
            s.file("a", true);
        }
        s.file("b", false);
        assert_eq!(
            s.json(),
            json!([["+", {"path": ["Pixel"]}], ["+", "a"], ["-", "b"]])
        );
        // Chosen anew: it covers what was said of its files before.
        s.group(json!({"path": ["Pixel"]}), true);
        assert_eq!(s.json().as_array().unwrap().len(), 3);
        assert_eq!(s.json()[2], json!(["+", {"path": ["Pixel"]}]));
        s.clear();
        let ids: Vec<String> = (0..SINGLES + 1).map(|n| n.to_string()).collect();
        assert!(!s.files(&ids, true) && s.is_empty(), "all of them or none");
        assert!(s.files(&ids[1..], true));
        assert!(!s.file("x", true) && s.file("5", false));
        for n in 0..GROUPS {
            assert!(s.group(json!({"path": [n.to_string()]}), true));
        }
        assert!(!s.group(json!({}), true));
    }

    #[test]
    fn what_is_on_the_page_is_marked_at_once() {
        let mut m = Marks::default();
        assert!(m.file(0, &file("a", true)) && !m.file(0, &file("a", false)));
        m.one("a", true);
        m.files(0..5, false);
        m.one("c", true);
        assert!(!m.file(0, &file("a", false)));
        assert!(m.file(2, &file("c", false)));
        assert!(m.file(7, &file("z", true)), "not touched: as alpd said");
        m.none();
        assert!(!m.file(7, &file("z", true)));
        m.all(true);
        assert!(m.file(9, &file("q", false)));
        m.one("q", false);
        assert!(!m.file(9, &file("q", true)));
    }

    #[test]
    fn folders_and_days_say_how_much_of_them() {
        let mut m = Marks::default();
        assert_eq!(m.of_folder(0, "Pixel", 3), Part::None);
        m.folder("Pixel", true);
        assert_eq!(m.of_folder(0, "Pixel", 3), Part::All);
        m.counted(&json!({"folders": [2, 0], "days": [4, 0, 1]}));
        assert_eq!(m.of_folder(0, "Pixel", 3), Part::Some);
        assert_eq!(m.of_folder(1, "Laptop", 3), Part::None);
        m.folder("Laptop", true);
        assert_eq!(m.of_folder(1, "Laptop", 3), Part::All);
        assert_eq!(m.of_days(0..1, 0, 4), Part::All);
        assert_eq!(m.of_days(0..2, 0, 9), Part::Some);
        assert_eq!(m.of_days(1..2, 4, 5), Part::None);
        m.all(true);
        assert_eq!(m.of_folder(1, "Laptop", 3), Part::All);
        assert_eq!(m.of_days(1..2, 4, 5), Part::All);
    }

    #[test]
    fn the_list_of_what_is_chosen() {
        let t = super::super::tests::texts();
        let l = Line::read(&json!([
            {"folder": ["DCIM", "100CANON"], "files": 26, "bytes": 159_000_000, "file": null},
            {"folder": ["DCIM"], "files": 1, "bytes": 5_100_000, "file": {"id": "f", "name": "To sort.jpg", "size_bytes": 5_100_000}},
            {"folder": [], "files": 58, "bytes": 990_000_000},
        ]));
        assert_eq!(l[0].name(&t), "100CANON");
        assert_eq!(l[0].sub(&t), "26 files · 159 MB");
        assert_eq!(l[0].way(&t), "DCIM › 100CANON");
        assert_eq!(l[1].sub(&t), "5.1 MB");
        assert_eq!(l[1].way(&t), "DCIM › To sort.jpg");
        assert_eq!(l[2].name(&t), "Whole device");
    }

    #[test]
    fn what_was_chosen_elsewhere_comes_on_top() {
        let mut s = Steps::default();
        s.file("a", true);
        let mut more = Steps::default();
        more.group(json!({"path": ["P"]}), true);
        more.file("b", false);
        assert!(s.add(&more));
        assert_eq!(
            s.json(),
            json!([["+", "a"], ["+", {"path": ["P"]}], ["-", "b"]])
        );
        // The same once more changes nothing.
        let was = s.clone();
        assert!(s.add(&more));
        assert_eq!(s, was);
        // More than alpd takes: what was there stays.
        let ids: Vec<String> = (0..SINGLES).map(|n| n.to_string()).collect();
        let mut full = Steps::default();
        assert!(full.files(&ids, true));
        assert!(!s.add(&full));
        assert_eq!(s, was);
    }

    #[test]
    fn a_range_has_its_folders_and_its_files() {
        assert_eq!(between(1, 4, 3), (1..3, 0..2));
        assert_eq!(between(4, 1, 3), (1..3, 0..2), "either way round");
        assert_eq!(between(0, 1, 3), (0..2, 0..0));
        assert_eq!(between(5, 5, 3), (3..3, 2..3));
        assert_eq!(between(2, 6, 0), (0..0, 2..7));
    }
}
