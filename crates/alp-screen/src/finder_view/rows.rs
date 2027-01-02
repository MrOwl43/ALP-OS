// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which rows the finder draws, and what stands in each. A gallery of a
//! million pictures is a list of rows here, each a few numbers; only the rows
//! in view become widgets. Every width and height is known before alpd has
//! sent a single file.
//!
//! An item is counted through the page: first the folders, then the files.

use std::ops::Range;

use super::{List, View};

/// Between two pictures, and between two days that share a line (demo 0.70).
pub const GAP: i32 = 4;
pub const DAY_GAP: i32 = 16;
/// Between two icons.
pub const ICON_GAP: i32 = 10;

/// A picture in a row: its item, and where it stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tile {
    pub item: usize,
    pub x: i32,
    pub w: i32,
}

/// The name of a day over its pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    /// The number of the day in [`List::days`].
    pub day: usize,
    pub x: i32,
    pub w: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    /// The days of a month; its name stands over them.
    Month(Range<usize>),
    Days(Vec<Head>),
    /// Pictures of one height; `last`: a day ends, so more air follows.
    Tiles {
        tiles: Vec<Tile>,
        last: bool,
    },
    /// Icons of one width.
    Icons(Range<usize>),
    Line(usize),
    /// "3 files without a picture".
    Rest(u64),
}

impl Row {
    /// The items in it.
    pub fn items(&self) -> Range<usize> {
        match self {
            Row::Tiles { tiles, .. } => match (tiles.first(), tiles.last()) {
                (Some(a), Some(b)) => a.item..b.item + 1,
                _ => 0..0,
            },
            Row::Icons(r) => r.clone(),
            Row::Line(n) => *n..*n + 1,
            _ => 0..0,
        }
    }
}

/// Rows kept for the whole page, with the place of every item in them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rows {
    pub rows: Vec<Row>,
    /// Items up to the end of each row: they stand in their order.
    ends: Vec<usize>,
    /// Columns of icons; 0: the rows are something else.
    columns: usize,
}

/// A picture is never wider than the page, nor a sliver nobody can press.
fn wide(shape: f32, h: i32, room: i32) -> i32 {
    ((h as f32 * shape).round() as i32).clamp((h / 3).max(24), room.max(24))
}

/// The pictures `from..to` in lines of `room`, from the left edge.
fn lines(shapes: &[f32], r: Range<usize>, h: i32, room: i32, out: &mut Vec<Row>) {
    let (mut line, mut x) = (Vec::new(), 0);
    for item in r {
        let w = wide(shapes.get(item).copied().unwrap_or(1.5), h, room);
        if x > 0 && x + w > room {
            out.push(Row::Tiles {
                tiles: std::mem::take(&mut line),
                last: false,
            });
            x = 0;
        }
        line.push(Tile { item, x, w });
        x += w + GAP;
    }
    if !line.is_empty() {
        out.push(Row::Tiles {
            tiles: line,
            last: true,
        });
    }
}

/// The gallery: months, in them the days, and small days beside each other
/// (demo 0.70 `.dw`). `h`: the height of a picture; `by_day`: in the order of
/// days, else one long row after another.
pub fn gallery(l: &List, h: i32, room: i32, by_day: bool) -> Rows {
    let mut rows = Vec::new();
    if !by_day {
        lines(&l.shapes, 0..l.shown, h, room, &mut rows);
    } else {
        let mut at = 0;
        let mut day = 0;
        while day < l.days.len() {
            let month = |n: usize| l.days[n].0.get(..7).unwrap_or_default();
            let end = (day..l.days.len())
                .find(|n| month(*n) != month(day))
                .unwrap_or(l.days.len());
            rows.push(Row::Month(day..end));
            at = month_rows(l, day..end, at, h, room, &mut rows);
            day = end;
        }
    }
    let other = l.total.kinds[2] + l.total.kinds[3];
    if other > 0 && l.shown > 0 {
        rows.push(Row::Rest(other));
    }
    Rows::new(rows, 0)
}

/// The days of one month; `at`: the place of their first picture. Answers the
/// place after them.
fn month_rows(
    l: &List,
    days: Range<usize>,
    mut at: usize,
    h: i32,
    room: i32,
    rows: &mut Vec<Row>,
) -> usize {
    // No day has no name of its own: the month says it.
    if l.days[days.start].0.is_empty() {
        let end = at + l.days[days.start].1;
        lines(&l.shapes, at..end, h, room, rows);
        return end;
    }
    let (mut heads, mut tiles, mut x) = (Vec::<Head>::new(), Vec::<Tile>::new(), 0);
    let close = |heads: &mut Vec<Head>, tiles: &mut Vec<Tile>, rows: &mut Vec<Row>| {
        if !heads.is_empty() {
            rows.push(Row::Days(std::mem::take(heads)));
            rows.push(Row::Tiles {
                tiles: std::mem::take(tiles),
                last: true,
            });
        }
    };
    for day in days {
        let r = at..at + l.days[day].1;
        at = r.end;
        // How wide the day is in one line; more than the page is enough.
        let mut need = -GAP;
        for n in r.clone() {
            need += wide(l.shapes.get(n).copied().unwrap_or(1.5), h, room) + GAP;
            if need > room {
                break;
            }
        }
        if x > 0 && x + need > room {
            close(&mut heads, &mut tiles, rows);
            x = 0;
        }
        if need > room {
            rows.push(Row::Days(vec![Head { day, x: 0, w: room }]));
            lines(&l.shapes, r, h, room, rows);
            continue;
        }
        // Its name needs some room, however narrow the picture is.
        let w = need.max(h * 2 / 3).min(room);
        heads.push(Head { day, x, w });
        let mut tx = x;
        for item in r {
            let w = wide(l.shapes.get(item).copied().unwrap_or(1.5), h, room);
            tiles.push(Tile { item, x: tx, w });
            tx += w + GAP;
        }
        x += w + DAY_GAP;
    }
    close(&mut heads, &mut tiles, rows);
    at
}

/// Icons at least `w` wide, as many beside each other as fit.
pub fn icons(items: usize, w: i32, room: i32) -> Rows {
    let n = ((room + ICON_GAP) / (w + ICON_GAP)).max(1) as usize;
    let rows = (0..items)
        .step_by(n)
        .map(|from| Row::Icons(from..(from + n).min(items)))
        .collect();
    Rows::new(rows, n)
}

pub fn lines_of(items: usize) -> Rows {
    Rows::new((0..items).map(Row::Line).collect(), 0)
}

/// A step with the arrow keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Go {
    Left,
    Right,
    Up,
    Down,
}

impl Rows {
    fn new(rows: Vec<Row>, columns: usize) -> Self {
        let ends = (rows.iter())
            .scan(0, |end, r| {
                *end += r.items().len();
                Some(*end)
            })
            .collect();
        Rows {
            rows,
            ends,
            columns,
        }
    }

    /// How many icons stand beside each other.
    pub fn columns(&self) -> usize {
        self.columns.max(1)
    }

    /// The row an item stands in.
    pub fn row_of(&self, item: usize) -> Option<usize> {
        let n = self.ends.partition_point(|end| *end <= item);
        (n < self.rows.len()).then_some(n)
    }

    /// The row a month of `year` starts with.
    pub fn year(&self, l: &List, year: &str) -> Option<usize> {
        self.rows.iter().position(
            |r| matches!(r, Row::Month(d) if l.days.get(d.start).is_some_and(|d| d.0.starts_with(year))),
        )
    }

    /// The month of a row: the one that stands at the top while it is read.
    pub fn month_at(&self, row: usize) -> Option<Range<usize>> {
        (self.rows.get(..=row)?.iter().rev()).find_map(|r| match r {
            Row::Month(d) => Some(d.clone()),
            _ => None,
        })
    }

    /// The middle of an item in its row.
    fn middle(&self, row: &Row, item: usize) -> i32 {
        match row {
            Row::Tiles { tiles, .. } => (tiles.iter())
                .find(|t| t.item == item)
                .map_or(0, |t| t.x + t.w / 2),
            Row::Icons(r) => (item - r.start) as i32,
            _ => 0,
        }
    }

    fn nearest(&self, row: &Row, x: i32) -> Option<usize> {
        row.items().min_by_key(|i| (self.middle(row, *i) - x).abs())
    }

    /// Where an arrow key leads from `item` (`None`: nothing is marked yet),
    /// of `items` in all.
    pub fn go(&self, item: Option<usize>, to: Go, items: usize) -> Option<usize> {
        let last = items.checked_sub(1)?;
        let Some(item) = item else {
            return Some(if matches!(to, Go::Left | Go::Up) {
                last
            } else {
                0
            });
        };
        match to {
            Go::Left => Some(item.saturating_sub(1)),
            Go::Right => Some((item + 1).min(last)),
            Go::Up | Go::Down => {
                let at = self.row_of(item)?;
                let x = self.middle(&self.rows[at], item);
                let next = if to == Go::Down {
                    self.rows[at + 1..].iter().find(|r| !r.items().is_empty())
                } else {
                    (self.rows[..at].iter().rev()).find(|r| !r.items().is_empty())
                };
                next.and_then(|r| self.nearest(r, x))
            }
        }
    }
}

/// The years of a gallery, newest first as they stand in it; none when there
/// is only one.
pub fn years(l: &List) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for (d, _) in &l.days {
        if let Some(y) = d.get(..4)
            && v.last().is_none_or(|x| x != y)
        {
            v.push(y.into());
        }
    }
    if v.len() > 1 { v } else { Vec::new() }
}

/// What a row of the page stands for: a folder, or a file of the pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Folder(usize),
    File(usize),
}

/// How many items the page has, and what each is.
pub fn items(l: &List, view: View) -> usize {
    match view {
        View::Gallery => l.shown,
        View::Folders => l.all_folders + l.shown,
    }
}

pub fn item(l: &List, view: View, n: usize) -> Item {
    match view {
        View::Folders if n < l.all_folders => Item::Folder(n),
        View::Folders => Item::File(n - l.all_folders),
        View::Gallery => Item::File(n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(days: &[(&str, usize)], shape: f32) -> List {
        let shown = days.iter().map(|d| d.1).sum();
        List {
            shown,
            days: days.iter().map(|(d, n)| (d.to_string(), *n)).collect(),
            shapes: vec![shape; shown],
            ..List::default()
        }
    }

    #[test]
    fn small_days_share_a_line_and_large_ones_do_not() {
        let l = list(
            &[
                ("2026-12-22", 1),
                ("2026-12-21", 2),
                ("2026-12-11", 9),
                ("2026-11-02", 1),
                ("", 3),
            ],
            1.5,
        );
        let r = gallery(&l, 100, 640, true);
        // 150 + 16 + 304 in one line; nine take three lines of four.
        let Row::Days(h) = &r.rows[1] else { panic!() };
        assert_eq!(
            h[..],
            [
                Head {
                    day: 0,
                    x: 0,
                    w: 150
                },
                Head {
                    day: 1,
                    x: 166,
                    w: 304
                }
            ]
        );
        let Row::Tiles { tiles, last } = &r.rows[2] else {
            panic!()
        };
        assert!(
            *last
                && tiles[2]
                    == Tile {
                        item: 2,
                        x: 320,
                        w: 150
                    }
        );
        assert!(matches!(&r.rows[3], Row::Days(h) if h.len() == 1 && h[0].day == 2));
        let per: Vec<usize> = (r.rows.iter()).map(|r| r.items().len()).collect();
        assert_eq!(per, [0, 0, 3, 0, 4, 4, 1, 0, 0, 1, 0, 3]);
        // Every picture stands once, in order, inside the page.
        let all: Vec<usize> = r.rows.iter().flat_map(|r| r.items()).collect();
        assert_eq!(all, (0..16).collect::<Vec<_>>());
        for row in &r.rows {
            if let Row::Tiles { tiles, .. } = row {
                assert!(tiles.iter().all(|t| t.x + t.w <= 640));
            }
        }
        for n in 0..16 {
            let at = r.row_of(n).unwrap();
            assert!(r.rows[at].items().contains(&n), "{n}");
        }
        assert_eq!(r.row_of(16), None);
        assert_eq!(r.month_at(5), Some(0..3));
        assert_eq!(r.month_at(8), Some(3..4));
        assert_eq!(years(&l), Vec::<String>::new());
        let two = list(&[("2026-01-01", 1), ("2025-12-31", 1), ("", 1)], 1.0);
        assert_eq!(years(&two), ["2026", "2025"]);
        assert_eq!(gallery(&two, 90, 500, true).year(&two, "2025"), Some(3));
    }

    #[test]
    fn a_strange_shape_stays_in_the_page() {
        let l = list(&[("2026-12-22", 3)], 3.5);
        let r = gallery(&l, 260, 300, true);
        for row in &r.rows {
            if let Row::Tiles { tiles, .. } = row {
                assert_eq!((tiles.len(), tiles[0].w), (1, 300));
            }
        }
        let mut l = list(&[("2026-12-22", 1)], 0.35);
        l.total.kinds[2] = 3;
        let r = gallery(&l, 90, 300, true);
        assert!(r.rows.contains(&Row::Rest(3)));
        assert_eq!(r.rows[2].items(), 0..1);
        let r = gallery(&l, 90, 300, false);
        assert_eq!(r.rows.len(), 2, "no days in another order");
    }

    #[test]
    fn a_million_pictures_are_laid_out_at_once() {
        let days: Vec<(String, usize)> = (0..5_000)
            .map(|n| {
                (
                    format!("20{:02}-{:02}-01", 99 - n / 60, 12 - n / 5 % 12),
                    200,
                )
            })
            .collect();
        let l = List {
            shown: 1_000_000,
            days,
            shapes: vec![1.5; 1_000_000],
            ..List::default()
        };
        let start = std::time::Instant::now();
        let r = gallery(&l, 150, 800, true);
        assert_eq!(
            r.rows.iter().map(|r| r.items().len()).sum::<usize>(),
            1_000_000
        );
        assert!(r.row_of(999_999).is_some());
        assert!(start.elapsed().as_secs() < 5);
    }

    #[test]
    fn the_arrow_keys_move_by_what_is_near() {
        let l = list(
            &[("2026-12-22", 1), ("2026-12-21", 2), ("2026-12-11", 9)],
            1.5,
        );
        let r = gallery(&l, 100, 640, true);
        let go = |i, g| r.go(Some(i), g, 12);
        assert_eq!(r.go(None, Go::Down, 12), Some(0));
        assert_eq!(r.go(None, Go::Left, 12), Some(11));
        assert_eq!(r.go(None, Go::Left, 0), None);
        assert_eq!(go(0, Go::Right), Some(1));
        assert_eq!(go(11, Go::Right), Some(11));
        assert_eq!(go(0, Go::Left), Some(0));
        // Item 2 stands at 320: the third of the line below.
        assert_eq!(go(2, Go::Down), Some(5));
        assert_eq!(go(5, Go::Up), Some(2));
        assert_eq!(go(0, Go::Up), None);
        assert_eq!(go(11, Go::Down), None);
        let i = icons(7, 129, 640);
        assert_eq!(i.columns(), 4);
        assert_eq!(i.go(Some(2), Go::Down, 7), Some(6));
        assert_eq!(i.go(Some(3), Go::Down, 7), Some(6), "the last row is short");
        assert_eq!(i.row_of(6), Some(1));
        assert_eq!(i.row_of(9), None);
        assert_eq!(icons(3, 200, 100).columns(), 1);
        let n = lines_of(5);
        assert_eq!(n.go(Some(1), Go::Down, 5), Some(2));
        assert_eq!(n.row_of(4), Some(4));
    }

    #[test]
    fn folders_stand_before_the_files() {
        let l = List {
            all_folders: 2,
            shown: 3,
            ..List::default()
        };
        assert_eq!(items(&l, View::Folders), 5);
        assert_eq!(item(&l, View::Folders, 1), Item::Folder(1));
        assert_eq!(item(&l, View::Folders, 2), Item::File(0));
        assert_eq!(item(&l, View::Gallery, 2), Item::File(2));
    }
}
