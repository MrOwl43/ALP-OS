// SPDX-License-Identifier: AGPL-3.0-or-later
//! The layout of a row that goes on in a second line when it is too narrow.

use alp_screen::wrapping::lines;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use std::cell::Cell;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Wrap {
        pub gap: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Wrap {
        const NAME: &'static str = "AlpWrap";
        type Type = super::Wrap;
        type ParentType = gtk4::LayoutManager;
    }

    impl ObjectImpl for Wrap {}

    impl LayoutManagerImpl for Wrap {
        fn request_mode(&self, _: &gtk4::Widget) -> gtk4::SizeRequestMode {
            gtk4::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            w: &gtk4::Widget,
            o: gtk4::Orientation,
            width: i32,
        ) -> (i32, i32, i32, i32) {
            let kids = kids(w);
            let gap = self.gap.get();
            if o == gtk4::Orientation::Horizontal {
                let min = kids.iter().map(|k| k.1).max().unwrap_or(0);
                let all: i32 = kids.iter().map(|k| k.2).sum();
                let gaps = gap * (kids.len() as i32 - 1).max(0);
                return (min, (all + gaps).max(min), -1, -1);
            }
            let width = if width < 0 { i32::MAX / 2 } else { width };
            let h = rows(&kids, gap, width);
            let high = h.iter().map(|r| r.1).sum::<i32>() + gap * (h.len() as i32 - 1).max(0);
            (high, high, -1, -1)
        }

        fn allocate(&self, w: &gtk4::Widget, width: i32, height: i32, _: i32) {
            let kids = kids(w);
            let gap = self.gap.get();
            let rtl = w.direction() == gtk4::TextDirection::Rtl;
            let rows = rows(&kids, gap, width);
            let high = rows.iter().map(|r| r.1).sum::<i32>() + gap * (rows.len() as i32 - 1).max(0);
            let mut y = ((height - high) / 2).max(0);
            for (line, h) in rows {
                let used: i32 = kids[line.clone()].iter().map(|k| k.2).sum::<i32>()
                    + gap * (line.len() as i32 - 1);
                let spread = kids[line.clone()]
                    .iter()
                    .filter(|k| k.0.compute_expand(gtk4::Orientation::Horizontal))
                    .count() as i32;
                let extra = if spread > 0 {
                    (width - used).max(0) / spread
                } else {
                    0
                };
                let mut x = 0;
                for (k, min, nat) in &kids[line] {
                    let more = if k.compute_expand(gtk4::Orientation::Horizontal) {
                        extra
                    } else {
                        0
                    };
                    let wide = (nat + more).min(width).max(*min);
                    let at = if rtl { width - x - wide } else { x };
                    k.size_allocate(&gtk4::Allocation::new(at, y, wide, h), -1);
                    x += wide + gap;
                }
                y += h + gap;
            }
        }
    }

    type Kid = (gtk4::Widget, i32, i32);

    /// The shown children with their least and natural widths.
    fn kids(w: &gtk4::Widget) -> Vec<Kid> {
        let mut out = Vec::new();
        let mut c = w.first_child();
        while let Some(k) = c {
            c = k.next_sibling();
            if k.should_layout() {
                let (min, nat, ..) = k.measure(gtk4::Orientation::Horizontal, -1);
                out.push((k, min, nat));
            }
        }
        out
    }

    /// The lines and how high each is.
    fn rows(kids: &[Kid], gap: i32, width: i32) -> Vec<(std::ops::Range<usize>, i32)> {
        let widths: Vec<i32> = kids.iter().map(|k| k.2).collect();
        lines(&widths, gap, width)
            .into_iter()
            .map(|r| {
                let h = kids[r.clone()]
                    .iter()
                    .map(|(k, min, nat)| {
                        k.measure(gtk4::Orientation::Vertical, (*nat).min(width).max(*min))
                            .1
                    })
                    .max()
                    .unwrap_or(0);
                (r, h)
            })
            .collect()
    }
}

glib::wrapper! {
    pub struct Wrap(ObjectSubclass<imp::Wrap>) @extends gtk4::LayoutManager;
}

/// Lets the children of `b` go on in a second line when they do not fit;
/// `gap` (at scale 1.0) stands between them, and between two lines.
pub fn wrap(b: &gtk4::Box, gap: i32) {
    let l: Wrap = glib::Object::new();
    l.imp().gap.set(super::px(gap));
    b.set_layout_manager(Some(l));
}
