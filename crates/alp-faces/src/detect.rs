// SPDX-License-Identifier: AGPL-3.0-or-later
//! YuNet output decoding, overlap removal and face quality.
//!
//! The decoding follows OpenCV's `FaceDetectorYN` (modules/objdetect/src/
//! face_detect.cpp, 4.x): three strides (8, 16, 32), the input padded to a
//! multiple of 32 on the right and bottom, score = sqrt(cls * obj), box
//! centre = (cell + offset) * stride, size = exp(value) * stride, five
//! points = (offset + cell) * stride, in the order right eye, left eye,
//! nose tip, right mouth corner, left mouth corner.

use std::fmt;

/// YuNet's strides, in output order.
pub const STRIDES: [usize; 3] = [8, 16, 32];
/// YuNet pads its input to a multiple of this.
pub const DIVISOR: usize = 32;

/// One face found in a photo, in pixels of the detector's input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Detection {
    /// Top-left corner and size of the face box.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Right eye, left eye, nose tip, right mouth corner, left mouth corner.
    pub landmarks: [[f32; 2]; 5],
    /// Detector confidence, 0 to 1.
    pub score: f32,
}

impl Detection {
    /// Only numbers, and a size.
    fn is_a_box(&self) -> bool {
        let edges = [self.x, self.y, self.x + self.w, self.y + self.h];
        self.w > 0.0
            && self.h > 0.0
            && (self.w * self.h).is_finite()
            && edges.iter().all(|v| v.is_finite())
            && self.landmarks.iter().flatten().all(|v| v.is_finite())
    }

    /// The same face with every coordinate multiplied by the factor of its
    /// direction (across, down), for a photo that was shrunk before
    /// detection.
    #[must_use]
    pub fn scaled(&self, (fx, fy): (f32, f32)) -> Self {
        let mut landmarks = self.landmarks;
        for p in &mut landmarks {
            p[0] *= fx;
            p[1] *= fy;
        }
        Self {
            x: self.x * fx,
            y: self.y * fy,
            w: self.w * fx,
            h: self.h * fy,
            landmarks,
            score: self.score,
        }
    }
}

/// YuNet's twelve outputs, borrowed from the runtime's buffers. Index 0, 1
/// and 2 are strides 8, 16 and 32.
pub struct YunetOutputs<'a> {
    pub cls: [&'a [f32]; 3],
    pub obj: [&'a [f32]; 3],
    pub bbox: [&'a [f32]; 3],
    pub kps: [&'a [f32]; 3],
}

/// An output did not have the length the input size implies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError {
    pub output: &'static str,
    pub stride: usize,
    pub expected: usize,
    pub found: usize,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "YuNet output {}_{} has {} values, expected {}",
            self.output, self.stride, self.found, self.expected
        )
    }
}

impl std::error::Error for DecodeError {}

/// The padded input size YuNet works on.
#[must_use]
pub fn padded_size(width: usize, height: usize) -> (usize, usize) {
    let pad = |v: usize| (v.max(1) - 1) / DIVISOR * DIVISOR + DIVISOR;
    (pad(width), pad(height))
}

/// Decodes every candidate at or above `score_threshold`. Call [`nms`] on
/// the result.
pub fn decode_yunet(
    out: &YunetOutputs<'_>,
    input_width: usize,
    input_height: usize,
    score_threshold: f32,
) -> Result<Vec<Detection>, DecodeError> {
    let (pad_w, pad_h) = padded_size(input_width, input_height);
    let mut found = Vec::new();
    for (i, &stride) in STRIDES.iter().enumerate() {
        let cols = pad_w / stride;
        let rows = pad_h / stride;
        let cells = cols * rows;
        check("cls", stride, out.cls[i], cells)?;
        check("obj", stride, out.obj[i], cells)?;
        check("bbox", stride, out.bbox[i], cells * 4)?;
        check("kps", stride, out.kps[i], cells * 10)?;
        let s = stride as f32;
        for r in 0..rows {
            for c in 0..cols {
                let idx = r * cols + c;
                let cls = out.cls[i][idx].clamp(0.0, 1.0);
                let obj = out.obj[i][idx].clamp(0.0, 1.0);
                let score = (cls * obj).sqrt();
                if score < score_threshold || !score.is_finite() {
                    continue;
                }
                let b = &out.bbox[i][idx * 4..idx * 4 + 4];
                let cx = (c as f32 + b[0]) * s;
                let cy = (r as f32 + b[1]) * s;
                let w = b[2].exp() * s;
                let h = b[3].exp() * s;
                let k = &out.kps[i][idx * 10..idx * 10 + 10];
                let mut landmarks = [[0.0f32; 2]; 5];
                for (n, p) in landmarks.iter_mut().enumerate() {
                    p[0] = (k[2 * n] + c as f32) * s;
                    p[1] = (k[2 * n + 1] + r as f32) * s;
                }
                let d = Detection {
                    x: cx - w / 2.0,
                    y: cy - h / 2.0,
                    w,
                    h,
                    landmarks,
                    score,
                };
                if d.is_a_box() {
                    found.push(d);
                }
            }
        }
    }
    Ok(found)
}

fn check(
    output: &'static str,
    stride: usize,
    v: &[f32],
    expected: usize,
) -> Result<(), DecodeError> {
    if v.len() == expected {
        Ok(())
    } else {
        Err(DecodeError {
            output,
            stride,
            expected,
            found: v.len(),
        })
    }
}

/// Overlap of two boxes: intersection over union, 0 to 1.
#[must_use]
pub fn iou(a: &Detection, b: &Detection) -> f32 {
    let x1 = a.x.max(b.x);
    let y1 = a.y.max(b.y);
    let x2 = (a.x + a.w).min(b.x + b.w);
    let y2 = (a.y + a.h).min(b.y + b.h);
    let inter = (x2 - x1).max(0.0) * (y2 - y1).max(0.0);
    let union = a.w * a.h + b.w * b.h - inter;
    if union <= 0.0 { 0.0 } else { inter / union }
}

/// Keeps the best-scoring box of every group of overlapping boxes, at most
/// `top_k` of them, best first.
#[must_use]
pub fn nms(mut candidates: Vec<Detection>, iou_threshold: f32, top_k: usize) -> Vec<Detection> {
    candidates.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = Vec::new();
    for c in candidates {
        if kept.len() >= top_k {
            break;
        }
        if kept.iter().all(|k| iou(k, &c) <= iou_threshold) {
            kept.push(c);
        }
    }
    kept
}

/// How usable a face is for building a person's reference faces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quality {
    /// Detector confidence.
    pub score: f32,
    /// Shorter side of the face box in pixels of the original photo.
    pub size: f32,
    /// How far the nose sits from the middle of the eyes, in eye distances:
    /// about 0 for a frontal face, growing as the head turns.
    pub turn: f32,
}

/// Limits for a "good" face. Faces below them are still kept and can be
/// named by context, but never become reference faces on their own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualityLimits {
    pub min_score: f32,
    pub min_size: f32,
    pub max_turn: f32,
}

impl Default for QualityLimits {
    fn default() -> Self {
        // Starting values; tune on the comparison test (ADR 0052, open item 1).
        Self {
            min_score: 0.8,
            min_size: 48.0,
            max_turn: 0.35,
        }
    }
}

impl Quality {
    /// Quality of a detection given in pixels of the original photo.
    #[must_use]
    pub fn of(d: &Detection) -> Self {
        let [re, le, nose, _, _] = d.landmarks;
        let eye_dx = le[0] - re[0];
        let eye_dy = le[1] - re[1];
        let eye_dist = (eye_dx * eye_dx + eye_dy * eye_dy).sqrt();
        let mid_x = (re[0] + le[0]) / 2.0;
        let mid_y = (re[1] + le[1]) / 2.0;
        // Nose offset along the eye line, so a tilted head is not "turned".
        let turn = if eye_dist > f32::EPSILON {
            ((nose[0] - mid_x) * eye_dx + (nose[1] - mid_y) * eye_dy).abs() / (eye_dist * eye_dist)
        } else {
            f32::INFINITY
        };
        Self {
            score: d.score,
            size: d.w.min(d.h),
            turn,
        }
    }

    #[must_use]
    pub fn is_good(&self, limits: &QualityLimits) -> bool {
        self.score >= limits.min_score
            && self.size >= limits.min_size
            && self.turn <= limits.max_turn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Empty outputs for a 64x64 input (padded 64x64): 64, 16 and 4 cells.
    fn empty() -> [Vec<f32>; 12] {
        let cells = [64usize, 16, 4];
        let mut v: [Vec<f32>; 12] = Default::default();
        for i in 0..3 {
            v[i] = vec![0.0; cells[i]];
            v[i + 3] = vec![0.0; cells[i]];
            v[i + 6] = vec![0.0; cells[i] * 4];
            v[i + 9] = vec![0.0; cells[i] * 10];
        }
        v
    }

    fn outputs(v: &[Vec<f32>; 12]) -> YunetOutputs<'_> {
        YunetOutputs {
            cls: [&v[0], &v[1], &v[2]],
            obj: [&v[3], &v[4], &v[5]],
            bbox: [&v[6], &v[7], &v[8]],
            kps: [&v[9], &v[10], &v[11]],
        }
    }

    #[test]
    fn padding_rounds_up_to_32() {
        assert_eq!(padded_size(64, 64), (64, 64));
        assert_eq!(padded_size(65, 33), (96, 64));
        assert_eq!(padded_size(1, 1), (32, 32));
    }

    #[test]
    fn decodes_one_face_like_opencv() {
        let mut v = empty();
        // Stride 16, row 1, column 2: cell index 1 * 4 + 2 = 6.
        let idx = 6;
        v[1][idx] = 0.81;
        v[4][idx] = 1.0;
        v[7][idx * 4..idx * 4 + 4].copy_from_slice(&[0.5, 0.5, 0.0, 1.0f32.ln()]);
        let kps: Vec<f32> = (0..10).map(|n| n as f32 * 0.1).collect();
        v[10][idx * 10..idx * 10 + 10].copy_from_slice(&kps);
        let got = decode_yunet(&outputs(&v), 64, 64, 0.5).unwrap();
        assert_eq!(got.len(), 1);
        let d = got[0];
        assert!((d.score - 0.9).abs() < 1e-6);
        // Centre (2.5 * 16, 1.5 * 16) = (40, 24); size 16 x 16.
        assert!((d.x - 32.0).abs() < 1e-4 && (d.y - 16.0).abs() < 1e-4);
        assert!((d.w - 16.0).abs() < 1e-4 && (d.h - 16.0).abs() < 1e-4);
        // Point 0: x = (0.0 + 2) * 16, y = (0.1 + 1) * 16.
        assert!((d.landmarks[0][0] - 32.0).abs() < 1e-4);
        assert!((d.landmarks[0][1] - 17.6).abs() < 1e-4);
    }

    #[test]
    fn wrong_output_length_is_an_error() {
        let mut v = empty();
        v[6].pop();
        let err = decode_yunet(&outputs(&v), 64, 64, 0.5).unwrap_err();
        assert_eq!(err.output, "bbox");
        assert_eq!(err.stride, 8);
    }

    fn boxed(x: f32, score: f32) -> Detection {
        Detection {
            x,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            landmarks: [[0.0; 2]; 5],
            score,
        }
    }

    #[test]
    fn nms_keeps_the_best_of_overlapping_boxes() {
        let kept = nms(
            vec![boxed(0.0, 0.7), boxed(1.0, 0.9), boxed(50.0, 0.8)],
            0.3,
            10,
        );
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].score, 0.9);
        assert_eq!(kept[1].x, 50.0);
        assert_eq!(
            nms(vec![boxed(0.0, 0.7), boxed(50.0, 0.8)], 0.3, 1).len(),
            1
        );
    }

    fn face(nose_x: f32, size: f32, score: f32) -> Detection {
        Detection {
            x: 0.0,
            y: 0.0,
            w: size,
            h: size,
            landmarks: [
                [40.0, 50.0],
                [80.0, 50.0],
                [nose_x, 70.0],
                [45.0, 90.0],
                [75.0, 90.0],
            ],
            score,
        }
    }

    #[test]
    fn frontal_and_turned_faces() {
        let limits = QualityLimits::default();
        assert!(Quality::of(&face(60.0, 120.0, 0.95)).is_good(&limits));
        let turned = Quality::of(&face(78.0, 120.0, 0.95));
        assert!(turned.turn > 0.4);
        assert!(!turned.is_good(&limits));
        assert!(!Quality::of(&face(60.0, 30.0, 0.95)).is_good(&limits));
        assert!(!Quality::of(&face(60.0, 120.0, 0.5)).is_good(&limits));
    }

    #[test]
    fn scaling_moves_box_and_points() {
        let d = face(60.0, 100.0, 0.9).scaled((2.0, 2.0));
        assert_eq!(d.w, 200.0);
        assert_eq!(d.landmarks[2], [120.0, 140.0]);
        assert_eq!(d.score, 0.9);
    }
}
