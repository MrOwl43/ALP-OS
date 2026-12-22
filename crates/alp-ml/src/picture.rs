// SPDX-License-Identifier: AGPL-3.0-or-later
//! Turning a photo preview into the picture model's input.
//!
//! SigLIP2 takes a square picture, stretched (not cropped) to its side,
//! with each colour scaled from 0..255 to -1..1, channels first.
//!
//! The photo service sends its preview (about 1440 pixels on the long side)
//! and plain bilinear shrinking from there to 224 would skip most pixels,
//! so the picture is first shrunk by averaging whole blocks to between one
//! and two times the target, then resized bilinearly. VERIFY the result
//! against the reference processor (the test task, step 3); small
//! differences are expected and matter little for search.

use alp_faces::image::resize;
use alp_faces::model::RgbImage;

/// Averages `f` x `f` blocks (edges included in the last block).
#[must_use]
pub fn box_shrink(img: &RgbImage, f: usize) -> RgbImage {
    if f <= 1 || img.width == 0 || img.height == 0 {
        return img.clone();
    }
    let w = img.width.div_ceil(f);
    let h = img.height.div_ceil(f);
    let mut out = RgbImage::filled(w, h, [0, 0, 0]);
    for oy in 0..h {
        let (y0, y1) = (oy * f, ((oy + 1) * f).min(img.height));
        for ox in 0..w {
            let (x0, x1) = (ox * f, ((ox + 1) * f).min(img.width));
            let mut sum = [0u32; 3];
            for y in y0..y1 {
                let row = &img.data[(y * img.width + x0) * 3..(y * img.width + x1) * 3];
                for px in row.as_chunks::<3>().0 {
                    for c in 0..3 {
                        sum[c] += u32::from(px[c]);
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            let avg = sum.map(|s| ((s + n / 2) / n) as u8);
            out.set(ox, oy, avg);
        }
    }
    out
}

/// Stretches `img` to `side` x `side`.
#[must_use]
pub fn square(img: &RgbImage, side: usize) -> RgbImage {
    let f = (img.width / side).min(img.height / side).max(1);
    let f = if f >= 2 { f } else { 1 };
    resize(&box_shrink(img, f), side, side)
}

/// The model's input: `[3, side, side]` values in -1..1, red first.
#[must_use]
pub fn input(img: &RgbImage, side: usize) -> Vec<f32> {
    let sq = square(img, side);
    let plane = side * side;
    let mut out = vec![0f32; 3 * plane];
    for (i, px) in sq.data.as_chunks::<3>().0.iter().enumerate() {
        for c in 0..3 {
            out[c * plane + i] = f32::from(px[c]) / 127.5 - 1.0;
        }
    }
    out
}

/// Scales a vector to length 1 (left as it is when it is all zeros).
pub fn normalise(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 && n.is_finite() {
        for x in v {
            *x /= n;
        }
    }
}

/// Largest picture decoded, in pixels. The photo service's previews are
/// about 1.5 million; this stops a crafted file from asking for gigabytes.
pub const MAX_PIXELS: usize = 50_000_000;

/// Width and height from a JPEG's frame header, read before decoding.
#[must_use]
pub fn jpeg_size(b: &[u8]) -> Option<(usize, usize)> {
    if !b.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let marker = b[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        // Markers without a length.
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        let len = usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
        if len < 2 {
            return None;
        }
        let is_frame = (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_frame {
            let f = b.get(i + 4..i + 9)?;
            let h = usize::from(u16::from_be_bytes([f[1], f[2]]));
            let w = usize::from(u16::from_be_bytes([f[3], f[4]]));
            return Some((w, h));
        }
        if marker == 0xDA {
            return None;
        }
        i += 2 + len;
    }
    None
}

/// Refuses a JPEG with no size, a zero side or more than [`MAX_PIXELS`].
pub fn check_jpeg(b: &[u8]) -> Result<(usize, usize), String> {
    let (w, h) = jpeg_size(b).ok_or("not a JPEG with a frame header")?;
    if w == 0 || h == 0 {
        return Err("picture with no size".into());
    }
    if w.saturating_mul(h) > MAX_PIXELS {
        return Err(format!("picture too large: {w} x {h}"));
    }
    Ok((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_channels_first_in_minus_one_to_one() {
        let img = RgbImage::filled(10, 6, [255, 0, 128]);
        let v = input(&img, 4);
        assert_eq!(v.len(), 3 * 16);
        assert!(v[..16].iter().all(|&x| (x - 1.0).abs() < 1e-6));
        assert!(v[16..32].iter().all(|&x| (x + 1.0).abs() < 1e-6));
        assert!(v[32..].iter().all(|&x| x.abs() < 0.01));
    }

    #[test]
    fn box_shrink_averages_and_keeps_edges() {
        let mut img = RgbImage::filled(5, 3, [0, 0, 0]);
        img.set(0, 0, [200, 100, 40]);
        let s = box_shrink(&img, 2);
        assert_eq!((s.width, s.height), (3, 2));
        assert_eq!(&s.data[..3], &[50, 25, 10]);
        assert_eq!(box_shrink(&img, 1).data, img.data);
    }

    #[test]
    fn square_reaches_the_side_from_any_size() {
        for (w, h) in [(1440, 1080), (224, 224), (100, 30), (1, 1)] {
            let s = square(&RgbImage::filled(w, h, [9, 9, 9]), 224);
            assert_eq!((s.width, s.height), (224, 224));
            assert!(s.data.iter().all(|&b| b == 9));
        }
    }

    #[test]
    fn jpeg_size_reads_the_frame_header() {
        // SOI, an APP0 of 4 bytes, SOF0 with 480 x 640, then SOS.
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
        j.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01, 0xE0, 0x02, 0x80, 0x03]);
        j.extend_from_slice(&[0u8; 9]);
        j.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02]);
        assert_eq!(jpeg_size(&j), Some((640, 480)));
        assert_eq!(check_jpeg(&j), Ok((640, 480)));
        // 65535 x 65535 is refused before decoding.
        let mut huge = j.clone();
        huge[13..17].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        assert!(check_jpeg(&huge).unwrap_err().contains("too large"));
        let mut zero = j.clone();
        zero[13..15].copy_from_slice(&[0, 0]);
        assert!(check_jpeg(&zero).is_err());
        assert_eq!(jpeg_size(b"\x89PNG"), None);
        assert_eq!(jpeg_size(&[0xFF, 0xD8, 0xFF, 0xDA, 0, 2]), None);
        assert_eq!(jpeg_size(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]), None);
        assert_eq!(jpeg_size(&[0xFF, 0xD8, 0xFF, 0xC0, 0, 17, 8]), None);
    }

    #[test]
    fn normalise_gives_length_one() {
        let mut v = [3.0, 4.0];
        normalise(&mut v);
        assert!((v[0] - 0.6).abs() < 1e-6 && (v[1] - 0.8).abs() < 1e-6);
        let mut z = [0.0, 0.0];
        normalise(&mut z);
        assert_eq!(z, [0.0, 0.0]);
    }
}
