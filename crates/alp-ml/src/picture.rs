// SPDX-License-Identifier: AGPL-3.0-or-later
//! Turning a photo preview into the picture model's input.
//!
//! SigLIP2 takes a square picture, stretched (not cropped) to its side,
//! with each colour scaled from 0..255 to -1..1, channels first.
//!
//! The resize is the one the model's own image processor uses: Pillow's
//! `Image.resize(..., BILINEAR)`. When shrinking, Pillow widens the
//! bilinear (triangle) filter by the shrink factor, so every source pixel
//! counts (an antialiased resize), works in fixed point with 22 fraction
//! bits, and rounds to whole 0..255 values after the across pass and again
//! after the down pass. [`square`] does the same steps in the same order,
//! so for the same decoded pixels it gives the same bytes.
//!
//! EXIF orientation is not applied, as in the model's processor: the photo
//! service's previews are already upright.

use alp_faces::model::RgbImage;

/// Pillow's fixed point: 32 bits minus 8 for the pixel minus 2 spare.
const PRECISION_BITS: u32 = 22;

/// One output pixel's taps: first source index and integer weights.
struct Taps {
    first: usize,
    weights: Vec<i32>,
}

/// Pillow's `precompute_coeffs` with the bilinear filter, then
/// `normalize_coeffs_8bpc`.
fn taps(in_size: usize, out_size: usize) -> Vec<Taps> {
    let scale = in_size as f64 / out_size as f64;
    let filterscale = scale.max(1.0);
    let support = filterscale; // bilinear support is 1.0
    let ss = 1.0 / filterscale;
    let one = f64::from(1u32 << PRECISION_BITS);
    (0..out_size)
        .map(|xx| {
            let center = (xx as f64 + 0.5) * scale;
            // C's (int) cast truncates toward zero.
            let xmin = ((center - support + 0.5) as i64).max(0) as usize;
            let xmax = (((center + support + 0.5) as i64) as usize).min(in_size);
            let n = xmax.saturating_sub(xmin);
            let mut k: Vec<f64> = (0..n)
                .map(|x| {
                    let t = ((x + xmin) as f64 - center + 0.5) * ss;
                    let t = t.abs();
                    if t < 1.0 { 1.0 - t } else { 0.0 }
                })
                .collect();
            let ww: f64 = k.iter().sum();
            if ww != 0.0 {
                for w in &mut k {
                    *w /= ww;
                }
            }
            let weights = k
                .iter()
                .map(|&w| {
                    if w < 0.0 {
                        (-0.5 + w * one) as i32
                    } else {
                        (0.5 + w * one) as i32
                    }
                })
                .collect();
            Taps {
                first: xmin,
                weights,
            }
        })
        .collect()
}

fn clip8(v: i32) -> u8 {
    (v >> PRECISION_BITS).clamp(0, 255) as u8
}

/// One pass of Pillow's 8-bit resample: `count` lines of `len` source
/// pixels, read with `at(line, index, channel)`, giving `taps.len()` pixels
/// per line.
fn pass(count: usize, taps: &[Taps], at: impl Fn(usize, usize, usize) -> u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(count * taps.len() * 3);
    for line in 0..count {
        for t in taps {
            for c in 0..3 {
                let mut acc: i32 = 1 << (PRECISION_BITS - 1);
                for (i, &w) in t.weights.iter().enumerate() {
                    acc = acc.wrapping_add(i32::from(at(line, t.first + i, c)).wrapping_mul(w));
                }
                out.push(clip8(acc));
            }
        }
    }
    out
}

/// Stretches `img` to `width` x `height` as Pillow's bilinear resize does.
#[must_use]
pub fn resize_like_pillow(img: &RgbImage, width: usize, height: usize) -> RgbImage {
    if img.width == 0 || img.height == 0 || width == 0 || height == 0 {
        return RgbImage::filled(width.max(1), height.max(1), [0, 0, 0]);
    }
    let across = width != img.width;
    let down = height != img.height;
    if !across && !down {
        return img.clone();
    }
    let vt = taps(img.height, height);
    // Pillow resizes across only the source rows the down pass will read.
    let (first_row, last_row) = if down {
        let last = vt.last().map_or(img.height, |t| t.first + t.weights.len());
        (vt.first().map_or(0, |t| t.first), last)
    } else {
        (0, img.height)
    };
    let mid = if across {
        let ht = taps(img.width, width);
        let rows = last_row - first_row;
        let data = pass(rows, &ht, |y, x, c| {
            img.data[((y + first_row) * img.width + x) * 3 + c]
        });
        RgbImage {
            width,
            height: rows,
            data,
        }
    } else {
        RgbImage {
            width: img.width,
            height: last_row - first_row,
            data: img.data[first_row * img.width * 3..last_row * img.width * 3].to_vec(),
        }
    };
    if !down {
        return mid;
    }
    let shifted: Vec<Taps> = vt
        .into_iter()
        .map(|t| Taps {
            first: t.first - first_row,
            weights: t.weights,
        })
        .collect();
    // Down the columns: line = output column, index = row.
    let cols = pass(mid.width, &shifted, |x, y, c| {
        mid.data[(y * mid.width + x) * 3 + c]
    });
    // `cols` is column-major; turn it back into rows.
    let mut data = vec![0u8; width * height * 3];
    for x in 0..mid.width {
        for y in 0..height {
            let from = (x * height + y) * 3;
            let to = (y * width + x) * 3;
            data[to..to + 3].copy_from_slice(&cols[from..from + 3]);
        }
    }
    RgbImage {
        width,
        height,
        data,
    }
}

/// Stretches `img` to `side` x `side`.
#[must_use]
pub fn square(img: &RgbImage, side: usize) -> RgbImage {
    resize_like_pillow(img, side, side)
}

/// The model's input: `[3, side, side]` values in -1..1, red first.
#[must_use]
pub fn input(img: &RgbImage, side: usize) -> Vec<f32> {
    let sq = square(img, side);
    let plane = side * side;
    let mut out = vec![0f32; 3 * plane];
    if plane == 0 {
        return out;
    }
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
            let f = b.get(i + 4..i + 2 + len)?;
            // Its own length, with three bytes for each colour.
            if f.len() < 6 || f.len() < 6 + 3 * usize::from(f[5]) {
                return None;
            }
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

    /// The same pattern Pillow was given (see the hashes' source below).
    fn pattern(w: usize, h: usize) -> RgbImage {
        let mut img = RgbImage::filled(w, h, [0, 0, 0]);
        for y in 0..h {
            for x in 0..w {
                img.set(
                    x,
                    y,
                    [
                        ((x * 37 + y * 11) % 256) as u8,
                        ((x * x + y * 3) % 256) as u8,
                        (((x ^ y) * 5) % 256) as u8,
                    ],
                );
            }
        }
        img
    }

    /// SHA-256 of Pillow 13.0's `Image.resize((w, h), Image.BILINEAR)` of
    /// [`pattern`], made with:
    /// `hashlib.sha256(make(w, h).resize((ow, oh), Image.BILINEAR).tobytes())`.
    #[test]
    fn resize_gives_pillows_bytes() {
        use bitcoin_hashes::{Hash, sha256};
        for (w, h, ow, oh, want) in [
            (
                50,
                37,
                13,
                9,
                "523fa34a4409d0f281f45a7a2fc69499e7911c1247689e32097ee5907e5e4343",
            ),
            (
                7,
                5,
                20,
                11,
                "e23a08f3cd6fc68b017336cf34e7062c66a24b9960b745b8f9e5467d6308d7b6",
            ),
            (
                64,
                48,
                64,
                20,
                "18bab5fcb9df96fdf46e1920d539f936703204b6c6dd8a73b965e622921c0302",
            ),
            (
                64,
                48,
                10,
                48,
                "b36b0134ed69377faad8c447cb6c0aa35d2f4743104e779ef88df109335fb5b8",
            ),
            (
                1440,
                1080,
                224,
                224,
                "8d5ad98c7da1bf243781e759cf75f0dd2b2c5c34953cf78fc62b0c158012192e",
            ),
            (
                1080,
                1440,
                256,
                256,
                "49674c9a4274195af2969675cc93704283ed55b3eade475b821b04bf0f7859b5",
            ),
        ] {
            let out = resize_like_pillow(&pattern(w, h), ow, oh);
            assert_eq!((out.width, out.height), (ow, oh));
            assert_eq!(
                sha256::Hash::hash(&out.data).to_string(),
                want,
                "{w}x{h} -> {ow}x{oh}"
            );
        }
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
