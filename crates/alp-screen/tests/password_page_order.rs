// SPDX-License-Identifier: AGPL-3.0-or-later
//! Every combination of the four [`PwAnswers`] flags against
//! [`password_page`]: the first answer that is missing is asked for, in the
//! order of demo 0.70, and "Ready to set up" shows only when none is.

use alp_screen::model::setup::{PwAnswers, PwPage, password_page};

#[test]
fn the_first_missing_answer_is_asked_for() {
    for mask in 0u8..16 {
        let has = |bit: u8| mask & bit != 0;
        let a = PwAnswers {
            sent: has(8),
            chosen: has(1),
            held: has(2),
            encrypt: has(4),
        };
        let want = match (mask & 7).trailing_ones() {
            _ if a.sent => PwPage::Making,
            0 => PwPage::Place,
            1 => PwPage::Password,
            2 => PwPage::Lock,
            _ => PwPage::Ready,
        };
        assert_eq!(password_page(a), want, "answers {a:?}");
    }
}
