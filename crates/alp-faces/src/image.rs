// SPDX-License-Identifier: AGPL-3.0-or-later
//! Picture helpers: shrinking a photo for the detector and, with the `onnx`
//! feature, decoding the JPEG previews Immich makes.

use crate::model::RgbImage;
use std::borrow::Cow;

/// Bilinear resize to exactly `width` x `height`.
#[must_use]
pub fn resize(img: &RgbImage, width: usize, height: usize) -> RgbImage {
    let mut out = RgbImage::filled(width.max(1), height.max(1), [0, 0, 0]);
    if img.width == 0 || img.height == 0 {
        return out;
    }
    let sx = img.width as f32 / out.width as f32;
    let sy = img.height as f32 / out.height as f32;
    for y in 0..out.height {
        // Pixel centres, clamped to the picture.
        let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, (img.height - 1) as f32);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(img.height - 1);
        let wy = fy - y0 as f32;
        for x in 0..out.width {
            let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (img.width - 1) as f32);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(img.width - 1);
            let wx = fx - x0 as f32;
            let mut px = [0u8; 3];
            for (c, p) in px.iter_mut().enumerate() {
                let at = |xx: usize, yy: usize| f32::from(img.data[(yy * img.width + xx) * 3 + c]);
                let top = at(x0, y0) * (1.0 - wx) + at(x1, y0) * wx;
                let bottom = at(x0, y1) * (1.0 - wx) + at(x1, y1) * wx;
                *p = (top * (1.0 - wy) + bottom * wy).round().clamp(0.0, 255.0) as u8;
            }
            out.set(x, y, px);
        }
    }
    out
}

/// Shrinks so the longer side is at most `max_side` (at least 1); returns
/// the picture and the factors (across, down) to multiply detector
/// coordinates by to get back to the original (1 when nothing was shrunk).
#[must_use]
pub fn fit(img: &RgbImage, max_side: usize) -> (Cow<'_, RgbImage>, (f32, f32)) {
    let max_side = max_side.max(1);
    let long = img.width.max(img.height);
    if long <= max_side {
        return (Cow::Borrowed(img), (1.0, 1.0));
    }
    let f = max_side as f32 / long as f32;
    let w = ((img.width as f32 * f).round() as usize).max(1);
    let h = ((img.height as f32 * f).round() as usize).max(1);
    let back = (img.width as f32 / w as f32, img.height as f32 / h as f32);
    (Cow::Owned(resize(img, w, h)), back)
}

/// Reads a file, but not more than `most` bytes of it.
#[cfg(feature = "onnx")]
pub fn read_up_to(path: &std::path::Path, most: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(most).read_to_end(&mut bytes))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(bytes)
}

/// Decodes a JPEG to RGB. Immich's previews are already turned upright, so
/// EXIF orientation is not applied here.
#[cfg(feature = "onnx")]
pub fn decode_jpeg(bytes: &[u8]) -> Result<RgbImage, String> {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut d = JpegDecoder::new_with_options(std::io::Cursor::new(bytes), opts);
    let data = d
        .decode()
        .map_err(|e| format!("not a readable JPEG: {e:?}"))?;
    let info = d.info().ok_or("JPEG without size")?;
    let (width, height) = (usize::from(info.width), usize::from(info.height));
    if data.len() != width * height * 3 {
        return Err(format!(
            "JPEG decoded to {} bytes, expected {}",
            data.len(),
            width * height * 3
        ));
    }
    Ok(RgbImage {
        width,
        height,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_shrinks_only_big_pictures() {
        let small = RgbImage::filled(100, 50, [9, 9, 9]);
        let (same, f) = fit(&small, 640);
        assert_eq!((same.width, same.height, f), (100, 50, (1.0, 1.0)));
        let big = RgbImage::filled(1280, 960, [9, 9, 9]);
        let (s, f) = fit(&big, 640);
        assert_eq!((s.width, s.height), (640, 480));
        assert_eq!(f, (2.0, 2.0));
        // Each side is rounded for itself.
        let thin = RgbImage::filled(1000, 3, [9, 9, 9]);
        let (s, f) = fit(&thin, 640);
        assert_eq!((s.width, s.height, f), (640, 2, (1.5625, 1.5)));
        let (s, f) = fit(&small, 0);
        assert_eq!((s.width, s.height, f), (1, 1, (100.0, 50.0)));
        let (s, _) = fit(&big, 640);
        assert_eq!(s.pixel(10.0, 10.0), Some([9, 9, 9]));
    }

    #[test]
    fn resize_keeps_a_left_right_split() {
        let mut img = RgbImage::filled(4, 2, [0, 0, 0]);
        for y in 0..2 {
            img.set(2, y, [255, 255, 255]);
            img.set(3, y, [255, 255, 255]);
        }
        let r = resize(&img, 2, 1);
        assert_eq!(r.pixel(0.0, 0.0).unwrap()[0], 0);
        assert_eq!(r.pixel(1.0, 0.0).unwrap()[0], 255);
    }
}
