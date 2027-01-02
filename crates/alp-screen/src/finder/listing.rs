// SPDX-License-Identifier: AGPL-3.0-or-later
//! One list of alpd's as the finder uses it: everything about the whole at
//! once, its files in pages around what is on the screen.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ops::Range;
use std::rc::{Rc, Weak};

use alp_screen::api::ApiError;
use alp_screen::finder_view::pick::Marks;
use alp_screen::finder_view::rows::{Item, item, items};
use alp_screen::finder_view::{File, Folder, List, Source, View, folders, page};
use alp_screen::paging::Pager;
use serde_json::{Value, json};

use crate::dialogs::Ctx;

/// Files in a page (alpd's own number), and folders.
const PAGE: usize = 200;
const FOLDERS: usize = 1000;
/// Pages kept: some screens up and down.
const KEPT: usize = 12;

/// What the page is told.
pub enum News {
    /// The list is there.
    Ready,
    /// These items can be shown now.
    Items(Range<usize>),
    /// The list is another by now: ask anew.
    Changed,
    /// The list did not come.
    Failed(ApiError),
    /// A page of it did not come.
    Missing(ApiError),
}

/// What a list is asked for.
pub struct Question {
    pub source: Source,
    pub view: View,
    /// The folder it shows.
    pub path: Vec<String>,
    pub ask: Value,
    /// Sent with everything about it: the place, the look at a disk.
    pub with: Value,
    /// What is chosen now.
    pub picked: Value,
}

pub struct Listing {
    ctx: Ctx,
    source: Source,
    view: View,
    /// The folder it shows.
    pub path: Vec<String>,
    with: Value,
    pub list: RefCell<List>,
    pub marks: RefCell<Marks>,
    files: RefCell<Pager<Option<File>>>,
    folders: RefCell<Pager<Folder>>,
    asked: RefCell<HashSet<(bool, usize)>>,
    pub ready: Cell<bool>,
    news: Box<dyn Fn(News)>,
}

/// `body` with the fields of `more`.
fn and(mut body: Value, more: &Value) -> Value {
    if let (Some(b), Some(m)) = (body.as_object_mut(), more.as_object()) {
        b.extend(m.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    body
}

impl Listing {
    pub fn ask(ctx: &Ctx, q: Question, news: impl Fn(News) + 'static) -> Rc<Self> {
        let source = q.source;
        let body = and(and(q.ask, &q.with), &json!({ "picked": q.picked }));
        let me = Rc::new(Listing {
            ctx: ctx.clone(),
            source,
            view: q.view,
            path: q.path,
            with: q.with,
            list: RefCell::default(),
            marks: RefCell::default(),
            files: RefCell::new(Pager::new(PAGE, KEPT)),
            folders: RefCell::new(Pager::new(FOLDERS, 4)),
            asked: RefCell::default(),
            ready: Cell::new(false),
            news: Box::new(news),
        });
        let w = Rc::downgrade(&me);
        // Read where it does not hold up the screen: a gallery of a million
        // pictures is a megabyte.
        ctx.run(
            move |c| {
                let v = c.post(source.list(), &body)?;
                Ok((List::read(&v), page(&v["files"])))
            },
            move |r: Result<(List, Vec<Option<File>>), ApiError>| {
                let Some(me) = w.upgrade() else { return };
                match r {
                    Ok((l, files)) => {
                        me.folders.borrow_mut().put(0, l.folders.clone());
                        me.files.borrow_mut().put(0, files);
                        me.list.replace(l);
                        me.ready.set(true);
                        (me.news)(News::Ready);
                    }
                    Err(e) => (me.news)(News::Failed(e)),
                }
            },
        );
        me
    }

    pub fn view(&self) -> View {
        self.view
    }

    pub fn items(&self) -> usize {
        items(&self.list.borrow(), self.view)
    }

    pub fn item(&self, n: usize) -> Item {
        item(&self.list.borrow(), self.view, n)
    }

    /// The items with these files of the pages.
    fn of_files(&self, r: Range<usize>) -> Range<usize> {
        let first = match self.view {
            View::Folders => self.list.borrow().all_folders,
            View::Gallery => 0,
        };
        first + r.start..first + r.end
    }

    /// The file at place `n` of the pages; `None`: it is on its way.
    pub fn file(self: &Rc<Self>, n: usize, picked: &dyn Fn() -> Value) -> Option<File> {
        let missing = self.files.borrow_mut().want(n);
        match missing {
            None => self.files.borrow().get(n).cloned().flatten(),
            Some(p) => {
                self.fetch(false, p, picked());
                None
            }
        }
    }

    /// The same, of what is here already.
    pub fn file_here(&self, n: usize) -> Option<File> {
        self.files.borrow().get(n).cloned().flatten()
    }

    pub fn folder_here(&self, n: usize) -> Option<Folder> {
        self.folders.borrow().get(n).cloned()
    }

    pub fn folder(self: &Rc<Self>, n: usize, picked: &dyn Fn() -> Value) -> Option<Folder> {
        let missing = self.folders.borrow_mut().want(n);
        match missing {
            None => self.folders.borrow().get(n).cloned(),
            Some(p) => {
                self.fetch(true, p, picked());
                None
            }
        }
    }

    /// Where the folder `name` stands, when it is here.
    pub fn place_of(&self, name: &str) -> Option<usize> {
        let f = self.folders.borrow();
        (0..self.list.borrow().all_folders).find(|n| f.get(*n).is_some_and(|f| f.name == name))
    }

    /// Where a file stands, when it is here.
    pub fn place_of_file(&self, id: &str) -> Option<usize> {
        let f = self.files.borrow();
        (0..self.list.borrow().shown).find(|n| {
            f.get(*n)
                .and_then(Option::as_ref)
                .is_some_and(|f| f.id == id)
        })
    }

    fn fetch(self: &Rc<Self>, of_folders: bool, p: usize, picked: Value) {
        if !self.asked.borrow_mut().insert((of_folders, p)) {
            return;
        }
        let (number, shown) = {
            let l = self.list.borrow();
            (l.number, l.shown)
        };
        let ask = if of_folders {
            json!({"list": number, "from": shown, "folders_from": p * FOLDERS})
        } else {
            json!({"list": number, "from": p * PAGE, "picked": picked})
        };
        let (body, path) = (and(ask, &self.with), self.source.list());
        let w: Weak<Self> = Rc::downgrade(self);
        self.ctx.run(
            move |c| {
                let v = c.post(path, &body)?;
                Ok((folders(&v["folders"]), page(&v["files"])))
            },
            move |r: Result<(Vec<Folder>, Vec<Option<File>>), ApiError>| {
                let Some(me) = w.upgrade() else { return };
                me.asked.borrow_mut().remove(&(of_folders, p));
                match r {
                    Ok((dirs, files)) => {
                        let items = if of_folders {
                            let n = dirs.len();
                            me.folders.borrow_mut().put(p, dirs);
                            p * FOLDERS..p * FOLDERS + n
                        } else {
                            let n = files.len();
                            me.files.borrow_mut().put(p, files);
                            me.of_files(p * PAGE..p * PAGE + n)
                        };
                        (me.news)(News::Items(items));
                    }
                    Err(e) if e.key == "files.changed" => (me.news)(News::Changed),
                    Err(e) => (me.news)(News::Missing(e)),
                }
            },
        );
    }

    /// How much is chosen, for this list; `lines`: as a list to read, too.
    pub fn count(
        self: &Rc<Self>,
        picked: Value,
        lines: bool,
        then: impl FnOnce(Result<Value, ApiError>) + 'static,
    ) {
        let n = self.list.borrow().number;
        let ask = json!({"picked": picked, "list": n, "lines": lines});
        self.ctx
            .post(self.source.chosen(), and(ask, &self.with), then);
    }

    /// The numbers of the files `r` of the pages.
    pub fn ids(
        self: &Rc<Self>,
        r: Range<usize>,
        then: impl FnOnce(Result<Vec<String>, ApiError>) + 'static,
    ) {
        let n = self.list.borrow().number;
        let ask = json!({"list": n, "from": r.start, "to": r.end});
        self.ctx
            .post(self.source.ids(), and(ask, &self.with), move |r| {
                then(r.map(|v| {
                    (v["ids"].as_array().into_iter().flatten())
                        .filter_map(|i| i.as_str().map(str::to_string))
                        .collect()
                }));
            });
    }
}
