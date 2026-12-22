// SPDX-License-Identifier: AGPL-3.0-or-later

//! Every combination of the six [`PwAnswers`] flags against
//! [`password_page`] (batch K89 task K1, local model; checked against the
//! code of 2026-12-21, which added the "Ready to set up" summary page).
//!
//! Order (demo 0.28): Saving > Where (place && !chosen) > Protect
//! (encrypt not answered) > Name (unnamed) >
//! Password (!held) > Summary.

use alp_screen::model::setup::{PwAnswers, PwPage, password_page};

fn expected(a: PwAnswers) -> PwPage {
    if a.saving {
        PwPage::Saving
    } else if a.place && !a.chosen {
        PwPage::Where
    } else if !a.encrypt {
        PwPage::Protect
    } else if a.unnamed {
        PwPage::Name
    } else if !a.held {
        PwPage::Password
    } else {
        PwPage::Summary
    }
}

#[test]
fn every_answer_combination_opens_the_right_page() {
    let mut seen = Vec::new();
    for mask in 0u8..64 {
        let a = PwAnswers {
            held: mask & 0b00_0001 != 0,
            saving: mask & 0b00_0010 != 0,
            place: mask & 0b00_0100 != 0,
            chosen: mask & 0b00_1000 != 0,
            encrypt: mask & 0b01_0000 != 0,
            unnamed: mask & 0b10_0000 != 0,
        };
        let page = password_page(a);
        assert_eq!(page, expected(a), "answers {a:?}");
        if !seen.contains(&page) {
            seen.push(page);
        }
    }
    // The table reaches every page the setup can show.
    assert_eq!(seen.len(), 6, "pages reached: {seen:?}");
}

#[test]
fn saving_wins_over_everything() {
    let a = PwAnswers {
        saving: true,
        place: true,
        ..PwAnswers::default()
    };
    assert_eq!(password_page(a), PwPage::Saving);
}
