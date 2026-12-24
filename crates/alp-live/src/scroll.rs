// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Reverse scroll direction" (ADR 0074): the library image/scroll/ makes,
//! loaded into cage, turns every mouse and touchpad round while a file
//! exists. alpd makes and removes that file.

use std::fs;
use std::io;
use std::path::Path;

/// The library, only in the image with the native screen.
const LIBRARY: &str = "/usr/lib/alp/libalp-scroll.so";
/// Reversed while this exists (image/scroll/alp-scroll.c).
const FILE: &str = "/run/alp/scroll-reversed";

/// Whether this image can turn the direction round.
pub fn supported() -> bool {
    Path::new(LIBRARY).exists()
}

/// Gives the whole screen this direction, from the next movement on.
pub fn apply(reversed: bool) {
    if supported()
        && let Err(e) = write(Path::new(FILE), reversed)
    {
        eprintln!("alpd: scroll direction not set: {e}");
    }
}

fn write(file: &Path, reversed: bool) -> io::Result<()> {
    if reversed {
        if let Some(d) = file.parent() {
            fs::create_dir_all(d)?;
        }
        return fs::write(file, "");
    }
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_there_only_while_reversed() {
        let f = std::env::temp_dir().join(format!("alp-scroll-{}", std::process::id()));
        write(&f, false).unwrap();
        assert!(!f.exists());
        write(&f, true).unwrap();
        write(&f, true).unwrap();
        assert!(f.exists());
        write(&f, false).unwrap();
        assert!(!f.exists());
    }
}
