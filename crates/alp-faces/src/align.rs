// SPDX-License-Identifier: AGPL-3.0-or-later
//! Turning a detected face into the 112x112 crop ArcFace-style models expect.
//!
//! The five reference points are the standard ArcFace template (the same
//! numbers InsightFace's `face_align.py` uses). The transform is a plain
//! least-squares similarity (rotation, one scale, shift) from the detected
//! points to the template, applied like OpenCV's `warpAffine` with bilinear
//! sampling and black outside the photo.

use crate::model::RgbImage;

/// Side of the aligned crop.
pub const CROP: usize = 112;

/// ArcFace template: right eye, left eye, nose, right mouth, left mouth
/// (in the person's own left/right, as YuNet reports them: the "right eye"
/// is on the left of the picture).
pub const TEMPLATE: [[f32; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

/// `x' = a*x - b*y + tx`, `y' = b*x + a*y + ty`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Similarity {
    pub a: f32,
    pub b: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Similarity {
    #[must_use]
    pub fn apply(&self, p: [f32; 2]) -> [f32; 2] {
        [
            self.a * p[0] - self.b * p[1] + self.tx,
            self.b * p[0] + self.a * p[1] + self.ty,
        ]
    }

    /// The reverse mapping, or `None` for a degenerate transform.
    #[must_use]
    pub fn inverse(&self) -> Option<Self> {
        let det = self.a * self.a + self.b * self.b;
        if det <= f32::EPSILON || !det.is_finite() {
            return None;
        }
        let a = self.a / det;
        let b = -self.b / det;
        Self {
            a,
            b,
            tx: -(a * self.tx - b * self.ty),
            ty: -(b * self.tx + a * self.ty),
        }
        .finite()
    }

    /// `None` when a number in it is not one.
    fn finite(self) -> Option<Self> {
        [self.a, self.b, self.tx, self.ty]
            .iter()
            .all(|v| v.is_finite())
            .then_some(self)
    }
}

/// Least-squares similarity mapping `src` onto `dst`. `None` when all
/// source points coincide.
#[must_use]
pub fn estimate(src: &[[f32; 2]; 5], dst: &[[f32; 2]; 5]) -> Option<Similarity> {
    let mean = |pts: &[[f32; 2]; 5]| {
        let (sx, sy) = pts
            .iter()
            .fold((0.0, 0.0), |(x, y), p| (x + p[0], y + p[1]));
        [sx / 5.0, sy / 5.0]
    };
    let ms = mean(src);
    let md = mean(dst);
    let (mut sxx, mut num_a, mut num_b) = (0.0f32, 0.0f32, 0.0f32);
    for (s, d) in src.iter().zip(dst) {
        let (xs, ys) = (s[0] - ms[0], s[1] - ms[1]);
        let (xd, yd) = (d[0] - md[0], d[1] - md[1]);
        sxx += xs * xs + ys * ys;
        num_a += xs * xd + ys * yd;
        num_b += xs * yd - ys * xd;
    }
    if sxx <= f32::EPSILON {
        return None;
    }
    let a = num_a / sxx;
    let b = num_b / sxx;
    Similarity {
        a,
        b,
        tx: md[0] - (a * ms[0] - b * ms[1]),
        ty: md[1] - (b * ms[0] + a * ms[1]),
    }
    .finite()
}

/// Cuts the aligned 112x112 face out of `image`, or `None` when the points
/// are degenerate.
#[must_use]
pub fn align(image: &RgbImage, landmarks: &[[f32; 2]; 5]) -> Option<RgbImage> {
    let to_crop = estimate(landmarks, &TEMPLATE)?;
    let to_photo = to_crop.inverse()?;
    let mut data = vec![0u8; CROP * CROP * 3];
    for v in 0..CROP {
        for u in 0..CROP {
            let [x, y] = to_photo.apply([u as f32, v as f32]);
            let px = sample(image, x, y);
            let o = (v * CROP + u) * 3;
            data[o..o + 3].copy_from_slice(&px);
        }
    }
    Some(RgbImage {
        width: CROP,
        height: CROP,
        data,
    })
}

fn sample(img: &RgbImage, x: f32, y: f32) -> [u8; 3] {
    if !x.is_finite() || !y.is_finite() {
        return [0; 3];
    }
    let x0 = x.floor();
    let y0 = y.floor();
    let fx = x - x0;
    let fy = y - y0;
    let mut acc = [0.0f32; 3];
    for (dy, wy) in [(0.0, 1.0 - fy), (1.0, fy)] {
        for (dx, wx) in [(0.0, 1.0 - fx), (1.0, fx)] {
            let w = wx * wy;
            if w == 0.0 {
                continue;
            }
            if let Some(p) = img.pixel(x0 + dx, y0 + dy) {
                for c in 0..3 {
                    acc[c] += w * f32::from(p[c]);
                }
            }
        }
    }
    acc.map(|v| v.round().clamp(0.0, 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
    }

    #[test]
    fn template_maps_to_itself() {
        let t = estimate(&TEMPLATE, &TEMPLATE).unwrap();
        assert!((t.a - 1.0).abs() < 1e-5 && t.b.abs() < 1e-5);
        assert!(t.tx.abs() < 1e-3 && t.ty.abs() < 1e-3);
    }

    #[test]
    fn recovers_a_rotated_scaled_shifted_face() {
        let truth = Similarity {
            a: 2.0 * 0.3f32.cos(),
            b: 2.0 * 0.3f32.sin(),
            tx: 140.0,
            ty: -25.0,
        };
        let photo = TEMPLATE.map(|p| truth.apply(p));
        let back = estimate(&photo, &TEMPLATE).unwrap();
        for (p, t) in photo.iter().zip(TEMPLATE) {
            assert!(close(back.apply(*p), t));
        }
        let inv = back.inverse().unwrap();
        assert!(close(inv.apply(TEMPLATE[2]), photo[2]));
    }

    #[test]
    fn degenerate_points_give_none() {
        assert!(estimate(&[[5.0, 5.0]; 5], &TEMPLATE).is_none());
        let img = RgbImage::filled(10, 10, [1, 2, 3]);
        assert!(align(&img, &[[5.0, 5.0]; 5]).is_none());
    }

    #[test]
    fn crop_puts_the_marked_eye_where_the_template_says() {
        // A 400x400 photo, face twice the template size at (100, 60), with a
        // white square on the right eye.
        let mut img = RgbImage::filled(400, 400, [20, 20, 20]);
        let photo = TEMPLATE.map(|p| [p[0] * 2.0 + 100.0, p[1] * 2.0 + 60.0]);
        let (ex, ey) = (photo[0][0] as usize, photo[0][1] as usize);
        for y in ey - 3..=ey + 3 {
            for x in ex - 3..=ex + 3 {
                img.set(x, y, [255, 255, 255]);
            }
        }
        let crop = align(&img, &photo).unwrap();
        assert_eq!(
            (crop.width, crop.height, crop.data.len()),
            (CROP, CROP, CROP * CROP * 3)
        );
        let (u, v) = (
            TEMPLATE[0][0].round() as usize,
            TEMPLATE[0][1].round() as usize,
        );
        assert_eq!(crop.data[(v * CROP + u) * 3], 255);
        assert_eq!(crop.data[(10 * CROP + 10) * 3], 20);
    }

    #[test]
    fn outside_the_photo_is_black() {
        let img = RgbImage::filled(50, 50, [200, 200, 200]);
        // A face near the corner, so part of the crop falls outside.
        let photo = TEMPLATE.map(|p| [p[0] - 40.0, p[1] - 40.0]);
        let crop = align(&img, &photo).unwrap();
        assert_eq!(&crop.data[0..3], &[0, 0, 0]);
    }
}
