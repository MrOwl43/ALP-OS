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
        "window.alp, .scenery, .alp button.swatch.{button} {{ \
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
