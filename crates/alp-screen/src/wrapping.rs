// SPDX-License-Identifier: AGPL-3.0-or-later
//! A row that goes on in a second line when the screen is narrow (large
//! text on a small laptop). Pure model; the GTK part is `style::wrap`.

use std::ops::Range;

/// Which children stand on which line: as many as fit in `width`, each with
/// its natural width, `gap` between two. A child wider than the line gets a
/// line of its own.
pub fn lines(widths: &[i32], gap: i32, width: i32) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let (mut from, mut used) = (0, 0);
    for (i, w) in widths.iter().enumerate() {
        let more = if i == from { *w } else { used + gap + w };
        if i > from && more > width {
            out.push(from..i);
            (from, used) = (i, *w);
        } else {
            used = more;
        }
    }
    if from < widths.len() {
        out.push(from..widths.len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_while_it_fits_and_more_when_it_does_not() {
        let w = [100, 100, 100];
        assert_eq!(lines(&w, 10, 320), vec![0..3]);
        assert_eq!(lines(&w, 10, 319), vec![0..2, 2..3]);
        assert_eq!(lines(&w, 10, 209), vec![0..1, 1..2, 2..3]);
        // Wider than the line: alone, never dropped.
        assert_eq!(lines(&[500, 20], 10, 100), vec![0..1, 1..2]);
        assert!(lines(&[], 10, 100).is_empty());
    }
}
