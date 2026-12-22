// SPDX-License-Identifier: AGPL-3.0-or-later

//! Every combination of the five [`PwAnswers`] flags against
//! [`password_page`] (batch K89 task K1, local model; checked against the
//! code of 2026-12-22, where the encrypt switch moved to the password page).
//!
//! Order: Saving > Where (place && !chosen) > Summary (password held and
//! encrypt answered) > Password.

use alp_screen::model::setup::{PwAnswers, PwPage, password_page};

fn expected(a: PwAnswers) -> PwPage {
    if a.saving {
        PwPage::Saving
    } else if a.place && !a.chosen {
        PwPage::Where
    } else if a.held && a.encrypt {
        PwPage::Summary
    } else {
        PwPage::Password
    }
}

#[test]
fn every_answer_combination_opens_the_right_page() {
    let mut seen = Vec::new();
    for mask in 0u8..32 {
        let a = PwAnswers {
            held: mask & 0b00001 != 0,
            saving: mask & 0b00010 != 0,
            place: mask & 0b00100 != 0,
            chosen: mask & 0b01000 != 0,
            encrypt: mask & 0b10000 != 0,
        };
        let page = password_page(a);
        assert_eq!(page, expected(a), "answers {a:?}");
        if !seen.contains(&page) {
            seen.push(page);
        }
    }
    // The table reaches every page the setup can show.
    assert_eq!(seen.len(), 4, "pages reached: {seen:?}");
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
