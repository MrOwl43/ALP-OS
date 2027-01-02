// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the page has room for. With large text, or on a small screen, the
//! menu, the files and what stands beside them do not fit in one line: the
//! files stay, and the other two take turns.

use super::Source;

/// The widths of the menu and of the information (or the list of what is
/// chosen) beside the files.
#[derive(Debug, Clone, Copy)]
pub struct Parts {
    pub side: i32,
    pub pane: i32,
}

/// What shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    pub side: bool,
    pub pane: bool,
    /// The tools have room for their words, not only for their signs.
    pub words: bool,
    /// Not even the search field has room for more than it needs.
    pub tight: bool,
}

/// What fits into `width`, with everything measured at a text size of 100%.
/// `pane`: what the person chose; `None` as long as they chose nothing.
pub fn room(source: Source, width: i32, parts: Parts, pane: Option<bool>) -> Room {
    // What the tools over the files need: with signs alone, and with words.
    let (signs, words) = if source.cart() {
        (470, 700)
    } else {
        (560, 860)
    };
    let rest = width - parts.side - parts.pane;
    let both = rest >= signs;
    let pane = pane.unwrap_or(match source {
        // The disk to save to stands there, and the folders of the files
        // lead everywhere that the menu does.
        Source::Export | Source::SecretOut => true,
        Source::Import => both,
        // Words help more than the information, which one press brings back.
        _ => rest >= words,
    });
    let side = both || !pane;
    let taken = if side { parts.side } else { 0 } + if pane { parts.pane } else { 0 };
    Room {
        side,
        pane,
        words: width - taken >= words,
        tight: width - taken < signs + 60,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: Parts = Parts {
        side: 206,
        pane: 252,
    };
    const EXPORT: Parts = Parts {
        side: 206,
        pane: 278,
    };

    fn shows(side: bool, pane: bool, words: bool) -> Room {
        let tight = false;
        Room {
            side,
            pane,
            words,
            tight,
        }
    }

    #[test]
    fn a_common_screen_shows_everything_as_in_the_demo() {
        assert_eq!(
            room(Source::Files, 1366, FILES, None),
            shows(true, true, true)
        );
        assert_eq!(
            room(Source::Export, 1338, EXPORT, None),
            shows(true, true, true)
        );
    }

    #[test]
    fn larger_text_leaves_what_helps_most() {
        let at = |s, pane| room(s, 1092, FILES, pane);
        assert_eq!(at(Source::Files, None), shows(true, false, true));
        assert_eq!(at(Source::Files, Some(true)), shows(true, true, false));
        assert_eq!(at(Source::Import, None), shows(true, true, false));
    }

    #[test]
    fn with_the_largest_text_the_menu_and_the_information_take_turns() {
        assert!(room(Source::Files, 760, FILES, None).tight);
        for width in [882, 732] {
            let at = |s, pane| Room {
                tight: false,
                ..room(s, width, FILES, pane)
            };
            assert_eq!(at(Source::Files, None), shows(true, false, false));
            assert_eq!(at(Source::Files, Some(true)), shows(false, true, false));
            assert_eq!(at(Source::Import, None), shows(true, false, false));
            // There the disk to save to has to be seen.
            assert_eq!(at(Source::Export, None), shows(false, true, false));
            assert_eq!(at(Source::Export, Some(false)), shows(true, false, false));
        }
    }
}
