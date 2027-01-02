// SPDX-License-Identifier: AGPL-3.0-or-later
//! The coloured drawings of demo 0.70 (`HOUSE`, `TI`): they keep their own
//! colours, unlike the icons.

use std::cell::RefCell;

use gtk4::glib;
use gtk4::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Art {
    /// The house between two trees: the archive is at home here.
    House,
    /// Photos one over the other.
    Gallery,
}

/// The house's windows by day, and lit at night.
const DAY: &str = "#ffd977";
const NIGHT: &str = "#ffe08a";

impl Art {
    fn svg(self) -> &'static str {
        match self {
            Art::House => include_str!("../../../../assets/art/house.svg"),
            Art::Gallery => include_str!("../../../../assets/art/gallery.svg"),
        }
    }

    /// The drawing's own width and height.
    fn size(self) -> (i32, i32) {
        match self {
            Art::House => (168, 124),
            Art::Gallery => (88, 72),
        }
    }
}

type Shown = (glib::WeakRef<gtk4::Picture>, Art, i32);

thread_local! {
    static SHOWN: RefCell<Vec<Shown>> = const { RefCell::new(Vec::new()) };
}

/// The drawing, `height` px high.
pub fn art(what: Art, height: i32) -> gtk4::Overlay {
    let p = gtk4::Picture::builder()
        .can_shrink(true)
        .content_fit(gtk4::ContentFit::Contain)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .can_target(false)
        .accessible_role(gtk4::AccessibleRole::Presentation)
        .build();
    // In an overlay it takes no more room than asked for: a picture in a
    // column asks for the height that its full width would need.
    let room = gtk4::Overlay::builder()
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .can_target(false)
        .build();
    room.add_overlay(&p);
    draw(&p, what, height);
    SHOWN.with(|v| {
        super::push_live(
            &mut v.borrow_mut(),
            (p.downgrade(), what, height),
            |(w, ..)| w.upgrade().is_some(),
        )
    });
    room
}

fn draw(p: &gtk4::Picture, what: Art, height: i32) {
    let (w, h) = what.size();
    let height = match what {
        Art::House => super::picture_px(height),
        Art::Gallery => super::px(height),
    };
    let width = height * w / h;
    if let Some(room) = p.parent() {
        room.set_size_request(width, height);
    }
    // Twice as fine, so it is sharp on any screen.
    let size = format!("<svg width=\"{}\" height=\"{}\" ", width * 2, height * 2);
    let svg = what.svg().replacen("<svg ", &size, 1);
    let svg = svg.replace(DAY, if super::dark() { NIGHT } else { DAY });
    match gtk4::gdk::Texture::from_bytes(&glib::Bytes::from_owned(svg.into_bytes())) {
        Ok(t) => {
            // The picture's own size is what was asked for, not the finer
            // one it is drawn with: where there is room it would grow.
            let (w, h) = (width as f32, height as f32);
            let s = gtk4::Snapshot::new();
            s.append_texture(&t, &gtk4::graphene::Rect::new(0.0, 0.0, w, h));
            p.set_paintable(
                s.to_paintable(Some(&gtk4::graphene::Size::new(w, h)))
                    .as_ref(),
            );
        }
        Err(e) => eprintln!("alp-screen: {what:?}: {e}"),
    }
}

/// Another look or scale.
pub(super) fn again() {
    SHOWN.with(|v| {
        v.borrow_mut()
            .retain(|(w, what, height)| match w.upgrade() {
                Some(p) => {
                    draw(&p, *what, *height);
                    true
                }
                None => false,
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_drawing_says_its_size() {
        for a in [Art::House, Art::Gallery] {
            let (w, h) = a.size();
            assert!(
                a.svg().contains(&format!("viewBox=\"0 0 {w} {h}\"")),
                "{a:?}"
            );
        }
        assert!(Art::House.svg().contains(DAY));
    }
}
