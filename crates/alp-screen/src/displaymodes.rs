// SPDX-License-Identifier: AGPL-3.0-or-later
//
// This module provides utilities for parsing, deduplicating, sorting,
// selecting a default mode, and generating scaled variants of display
// modes.  A mode is represented by its resolution (width × height) and
// refresh rate in millihertz (`hz_milli`).
//
// The parsing function accepts lines of the form:
//
//     1920x1080@60.000
//
// Lines may be separated by newlines or spaces.  Empty lines are
// ignored.  If any line cannot be parsed the function returns
// `ModeParseError::ParseError`.  If no valid mode lines are found the
// function returns `ModeParseError::NoModesFound`.
//
// The module also provides:
//
//   * `dedupe_and_sort`: removes duplicate modes and sorts them by
//     decreasing area (largest first).
//   * `pick_default`: selects a default mode: if a preferred mode is
//     supplied and exists in the list it is returned, otherwise the
//     first mode in the list (the largest) is returned.
//   * `scale_modes`: for each mode generates scaled variants for the
//     scaling factors 100, 125, 150 and 200.  A scaled variant is
//     included only if the effective width (width × scale / 100) is
//     at least 1024.
//
// The module is intentionally self‑contained; it only depends on the
// standard library and `serde_json` for potential future extensions.

use std::collections::HashSet;
use std::fmt;

/// A display mode consisting of a width, height and refresh rate in
/// millihertz (`hz_milli`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub hz_milli: u32,
}

impl Mode {
    /// Returns the area of the mode.
    #[inline]
    fn area(&self) -> u64 {
        (self.width as u64) * (self.height as u64)
    }
}

/// Errors that can arise while parsing a list of modes.
#[derive(Debug, PartialEq, Eq)]
pub enum ModeParseError {
    /// The input string contained no mode lines.
    NoModesFound,
    /// At least one mode line could not be parsed.
    ParseError,
}

impl fmt::Display for ModeParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ModeParseError::NoModesFound => write!(f, "no modes found in input"),
            ModeParseError::ParseError => write!(f, "failed to parse mode line"),
        }
    }
}

impl std::error::Error for ModeParseError {}

/// Parses a string containing one or more mode lines in the form
/// `WIDTHxHEIGHT@HZ` into a vector of `Mode` objects.  The returned
/// vector is deduplicated and sorted by decreasing area.
///
/// # Errors
///
/// * `ModeParseError::NoModesFound` – if no valid mode lines are
///   found.
/// * `ModeParseError::ParseError` – if any line cannot be parsed.
pub fn parse(input: &str) -> Result<Vec<Mode>, ModeParseError> {
    let mut modes: Vec<Mode> = Vec::new();

    for line in input.split_whitespace() {
        // Expect: WIDTHxHEIGHT@HZ
        let parts: Vec<&str> = line.split('@').collect();
        if parts.len() != 2 {
            return Err(ModeParseError::ParseError);
        }
        let resolution = parts[0];
        let hz_str = parts[1];

        let res_parts: Vec<&str> = resolution.split('x').collect();
        if res_parts.len() != 2 {
            return Err(ModeParseError::ParseError);
        }

        let width: u32 = res_parts[0]
            .parse()
            .map_err(|_| ModeParseError::ParseError)?;
        let height: u32 = res_parts[1]
            .parse()
            .map_err(|_| ModeParseError::ParseError)?;

        let hz_f: f32 = hz_str.parse().map_err(|_| ModeParseError::ParseError)?;
        // A mode without a size or a rate is none.
        if width == 0 || height == 0 || !(hz_f > 0.0 && hz_f <= 10_000.0) {
            return Err(ModeParseError::ParseError);
        }
        let hz_milli = (hz_f * 1000.0).round() as u32;

        modes.push(Mode {
            width,
            height,
            hz_milli,
        });
    }

    if modes.is_empty() {
        return Err(ModeParseError::NoModesFound);
    }

    // Deduplicate and sort
    let mut set = HashSet::new();
    let mut unique: Vec<Mode> = Vec::new();
    for m in modes {
        if set.insert(m.clone()) {
            unique.push(m);
        }
    }
    unique.sort_by_key(|a| std::cmp::Reverse(a.area()));
    Ok(unique)
}

/// Selects a default mode from a list of modes.
///
/// * If `preferred` is `Some(m)` and a mode equal to `m` is present,
///   that mode is returned.
/// * Otherwise the first mode in the list (the largest) is returned.
///
/// If the list is empty `None` is returned.
pub fn pick_default(modes: &[Mode], preferred: Option<&Mode>) -> Option<Mode> {
    if modes.is_empty() {
        return None;
    }

    if let Some(pref) = preferred
        && modes.iter().any(|m| m == pref)
    {
        return Some(pref.clone());
    }

    Some(modes[0].clone())
}

/// Generates scaled variants of each mode for the scaling factors
/// 100, 125, 150 and 200.  A scaled variant is included only if the
/// effective width (width × scale / 100) is at least 1024.
///
/// The returned vector is deduplicated and sorted by decreasing area.
pub fn scale_modes(modes: &[Mode]) -> Vec<Mode> {
    const FACTORS: [u32; 4] = [100, 125, 150, 200];
    let mut result: Vec<Mode> = Vec::new();

    for m in modes {
        for &f in &FACTORS {
            let scaled = |n: u32| u32::try_from(u64::from(n) * u64::from(f) / 100).ok();
            let (Some(w_scaled), Some(h_scaled)) = (scaled(m.width), scaled(m.height)) else {
                continue;
            };
            if w_scaled < 1024 {
                continue;
            }
            result.push(Mode {
                width: w_scaled,
                height: h_scaled,
                hz_milli: m.hz_milli,
            });
        }
    }

    // Deduplicate and sort
    let mut set = HashSet::new();
    let mut unique: Vec<Mode> = Vec::new();
    for m in result {
        if set.insert(m.clone()) {
            unique.push(m);
        }
    }
    unique.sort_by_key(|a| std::cmp::Reverse(a.area()));
    unique
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_basic() {
        let input = "1920x1080@60.000\n1280x720@60.000\n";
        let modes = parse(input).unwrap();
        assert_eq!(modes.len(), 2);
        assert_eq!(
            modes[0],
            Mode {
                width: 1920,
                height: 1080,
                hz_milli: 60000
            }
        );
        assert_eq!(
            modes[1],
            Mode {
                width: 1280,
                height: 720,
                hz_milli: 60000
            }
        );
    }

    #[test]
    fn two_modes_on_one_line_and_impossible_ones() {
        assert_eq!(parse("1920x1080@60 1280x720@50").unwrap().len(), 2);
        for bad in [
            "0x1080@60",
            "1920x0@60",
            "1920x1080@0",
            "1920x1080@-60",
            "1920x1080@NaN",
            "1920x1080@inf",
        ] {
            assert_eq!(parse(bad).unwrap_err(), ModeParseError::ParseError, "{bad}");
        }
        let big = parse("4000000000x3@60").unwrap();
        assert_eq!(scale_modes(&big).len(), 1);
    }

    #[test]
    fn test_parse_no_modes() {
        let input = "";
        let err = parse(input).unwrap_err();
        assert_eq!(err, ModeParseError::NoModesFound);
    }

    #[test]
    fn test_parse_garbage() {
        let input = "garbage\n";
        let err = parse(input).unwrap_err();
        assert_eq!(err, ModeParseError::ParseError);
    }

    #[test]
    fn test_dedupe_and_sort() {
        let input = "800x600@60.000\n800x600@60.000\n1024x768@60.000\n";
        let modes = parse(input).unwrap();
        assert_eq!(modes.len(), 2);
        assert_eq!(
            modes[0],
            Mode {
                width: 1024,
                height: 768,
                hz_milli: 60000
            }
        );
        assert_eq!(
            modes[1],
            Mode {
                width: 800,
                height: 600,
                hz_milli: 60000
            }
        );
    }

    #[test]
    fn test_pick_default_with_preferred() {
        let input = "1920x1080@60.000\n1280x720@60.000\n";
        let modes = parse(input).unwrap();
        let pref = Mode {
            width: 1280,
            height: 720,
            hz_milli: 60000,
        };
        let chosen = pick_default(&modes, Some(&pref));
        assert_eq!(chosen, Some(pref));
    }

    #[test]
    fn test_pick_default_without_preferred() {
        let input = "1920x1080@60.000\n1280x720@60.000\n";
        let modes = parse(input).unwrap();
        let chosen = pick_default(&modes, None);
        assert_eq!(
            chosen,
            Some(Mode {
                width: 1920,
                height: 1080,
                hz_milli: 60000
            })
        );
    }

    #[test]
    fn test_scale_modes() {
        let input = "800x600@60.000\n1024x768@60.000\n1920x1080@60.000\n";
        let modes = parse(input).unwrap();
        let scaled = scale_modes(&modes);
        // 800x600 scaled by any factor is <1024, so not present.
        assert!(!scaled.iter().any(|m| m.width == 800));
        // 1024x768 scaled by 100 is 1024x768, so present.
        assert!(scaled.iter().any(|m| m.width == 1024 && m.height == 768));
        // 1920x1080 scaled by 100,125,150,200 are all present.
        let expected_sizes = vec![(1920, 1080), (2400, 1350), (2880, 1620), (3840, 2160)];
        for (w, h) in expected_sizes {
            assert!(scaled.iter().any(|m| m.width == w && m.height == h));
        }
        // Ensure sorting by area largest first
        assert!(scaled[0].area() >= scaled[1].area());
    }
}
