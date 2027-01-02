// SPDX-License-Identifier: AGPL-3.0-or-later
//! The landscape behind every page (demo 0.70): a valley by day in the
//! light look, the same valley at night in the dark one.
//!
//! It has a style provider of its own, under the sheet's: the picture is
//! read again only when the look changes, not at every change of a colour
//! or of the text size.

use std::cell::RefCell;

use gtk4::glib;

use super::Look;
use alp_screen::colours::{Kind, LANDSCAPE, PAPERS, swatch};

const DAY: &[u8] = include_bytes!("../../../../assets/scenery/day.jpg");
const NIGHT: &[u8] = include_bytes!("../../../../assets/scenery/night.jpg");

thread_local! {
    static PROVIDER: RefCell<Option<gtk4::CssProvider>> = const { RefCell::new(None) };
}

fn css(look: Look) -> String {
    let picture = match look {
        Look::Dark => NIGHT,
        Look::Light => DAY,
    };
    let url = format!("data:image/jpeg;base64,{}", glib::base64_encode(picture));
    // The round button that chooses it shows it too.
    let button = PAPERS.iter().position(|p| p.0 == LANDSCAPE).unwrap_or(0);
    let button = swatch(Kind::Home, button);
    format!(
        "window.alp, .alp button.swatch.{button} {{ \
         background-image: url(\"{url}\"); background-size: cover; \
         background-position: center; background-repeat: no-repeat; }}\n"
    )
}

/// Shows the landscape of `look`.
pub fn show(look: Look) {
    PROVIDER.with(|p| {
        p.borrow_mut()
            .get_or_insert_with(|| {
                let prov = gtk4::CssProvider::new();
                if let Some(d) = gtk4::gdk::Display::default() {
                    gtk4::style_context_add_provider_for_display(
                        &d,
                        &prov,
                        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION - 1,
                    );
                }
                prov
            })
            .load_from_string(&css(look));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use alp_screen::colours::contrast;
    use gtk4::{gdk_pixbuf, gio};

    /// The strong text colour of a look's named colours.
    fn words(names: &str) -> &str {
        let at = names.find("a_txt ").unwrap() + "a_txt ".len();
        names.get(at..at + 7).unwrap()
    }

    /// Pages without a sheet write on the picture itself, in the middle of
    /// the screen and in the strong colour (`.panel.bare`). The mist of the
    /// night picture is a little lighter in a few places beside the cards.
    #[test]
    fn words_can_be_read_on_the_landscape() {
        for (picture, names) in [(DAY, super::super::LIGHT), (NIGHT, super::super::DARK)] {
            let file = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_static(picture));
            // One pixel for about the width of two letters.
            let small = gdk_pixbuf::Pixbuf::from_stream_at_scale(
                &file,
                68,
                38,
                false,
                gio::Cancellable::NONE,
            )
            .unwrap();
            let bytes = small.read_pixel_bytes();
            let (row, one) = (small.rowstride() as usize, small.n_channels() as usize);
            let mut faint = 0;
            for y in 3..31 {
                for x in 13..55 {
                    let p = &bytes[y * row + x * one..][..3];
                    let ground = format!("#{:02x}{:02x}{:02x}", p[0], p[1], p[2]);
                    let c = contrast(words(names), &ground);
                    assert!(c >= 3.9, "{x},{y}: {ground} {c:.1}");
                    faint += usize::from(c < 4.5);
                }
            }
            assert!(faint * 50 < 28 * 42, "{faint} places are too faint");
        }
    }

    #[test]
    fn each_look_has_its_own_picture() {
        let (day, night) = (css(Look::Light), css(Look::Dark));
        assert!(day != night);
        for c in [day, night] {
            // A JPEG file, and no larger than a page should need.
            assert!(c.contains("base64,/9j/"));
            assert!(c.len() < 400_000, "{}", c.len());
        }
    }
}
