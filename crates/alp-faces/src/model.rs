// SPDX-License-Identifier: AGPL-3.0-or-later
//! The two face models, the interface they run behind, and the input
//! layouts they expect.
//!
//! The model files are not in the repository: `image/faces/fetch.sh`
//! downloads them into the image, pinned by size and SHA-256
//! (`image/faces/models.lock`, which must match [`YUNET`] and [`AURAFACE`]).
//! A file is checked again against these values before it is loaded.

use crate::align;
use crate::detect::{self, Detection, Quality, QualityLimits};
use std::fmt;

/// Length of an AuraFace embedding.
pub const EMBEDDING_DIM: usize = 512;

/// What we ship, where it comes from and under which terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelInfo {
    pub name: &'static str,
    pub role: &'static str,
    pub source: &'static str,
    /// Licence of the model file itself.
    pub licence: &'static str,
    /// What is known about the data it was trained on.
    pub training_data: &'static str,
    /// File name on the box (in [`MODEL_DIR`]).
    pub file: &'static str,
    /// Size in bytes of the exact file.
    pub size: u64,
    /// SHA-256 of the exact file, lower-case hex.
    pub sha256: &'static str,
}

/// Where the image puts the model files (read-only system image).
pub const MODEL_DIR: &str = "/usr/lib/alp/faces";

/// Face finder (ADR 0052).
pub const YUNET: ModelInfo = ModelInfo {
    name: "YuNet 2023mar",
    role: "finds faces and five face points",
    source: "OpenCV Zoo, models/face_detection_yunet",
    licence: "MIT",
    training_data: "WIDER FACE (CC BY-NC-ND 4.0) per the libfacedetection.train project; VERIFY",
    file: "face_detection_yunet_2023mar.onnx",
    size: 232_589,
    sha256: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
};

/// Face recogniser (ADR 0052).
pub const AURAFACE: ModelInfo = ModelInfo {
    name: "AuraFace v1 (recognition file only)",
    role: "turns an aligned face into 512 numbers",
    source: "Hugging Face fal/AuraFace-v1; the repository also carries InsightFace's own \
             detector and helper files, which are research-only and are not used",
    licence: "Apache-2.0",
    training_data: "\"a commercial dataset comprising face images from various sources\" (model card)",
    file: "auraface_glintr100.onnx",
    size: 260_694_151,
    sha256: "a7933ea5330113b01c9b60351d8f4c33003f145d8470ac5f0e52ee2effe25c60",
};

/// An 8-bit RGB picture, rows top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl RgbImage {
    #[must_use]
    pub fn filled(width: usize, height: usize, rgb: [u8; 3]) -> Self {
        Self {
            width,
            height,
            data: rgb.repeat(width * height),
        }
    }

    /// The pixel at whole-number coordinates, `None` outside.
    #[must_use]
    pub fn pixel(&self, x: f32, y: f32) -> Option<[u8; 3]> {
        // What is not a number is outside too.
        let inside =
            (0.0..self.width as f32).contains(&x) && (0.0..self.height as f32).contains(&y);
        if !inside {
            return None;
        }
        let o = (y as usize * self.width + x as usize) * 3;
        self.data.get(o..)?.first_chunk().copied()
    }

    /// A place outside the picture is left alone.
    pub fn set(&mut self, x: usize, y: usize, rgb: [u8; 3]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let o = (y * self.width + x) * 3;
        self.data[o..o + 3].copy_from_slice(&rgb);
    }
}

/// A model could not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelError(pub String);

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "face model: {}", self.0)
    }
}

impl std::error::Error for ModelError {}

/// Finds faces. An implementation runs YuNet on [`yunet_input`] and decodes
/// with [`detect::decode_yunet`] and [`detect::nms`].
pub trait FaceDetector {
    fn detect(&mut self, image: &RgbImage) -> Result<Vec<Detection>, ModelError>;
}

/// Turns an aligned 112x112 face into [`EMBEDDING_DIM`] numbers. An
/// implementation runs AuraFace on [`arcface_input`].
pub trait FaceEmbedder {
    fn embed(&mut self, aligned: &RgbImage) -> Result<Vec<f32>, ModelError>;
}

/// YuNet's input: BGR, values 0 to 255, channels first, padded with zeros
/// on the right and bottom to a multiple of 32 (OpenCV's `blobFromImage`
/// defaults). Returns the tensor and its padded width and height.
#[must_use]
pub fn yunet_input(image: &RgbImage) -> (Vec<f32>, usize, usize) {
    let (pw, ph) = detect::padded_size(image.width, image.height);
    (bgr_planes(image, pw, ph), pw, ph)
}

/// [`yunet_input`] on a canvas of `pw` times `ph`, no smaller than the image.
#[must_use]
pub fn bgr_planes(image: &RgbImage, pw: usize, ph: usize) -> Vec<f32> {
    let plane = pw * ph;
    let mut t = vec![0.0f32; plane * 3];
    for y in 0..image.height {
        for x in 0..image.width {
            let o = (y * image.width + x) * 3;
            let i = y * pw + x;
            t[i] = f32::from(image.data[o + 2]);
            t[plane + i] = f32::from(image.data[o + 1]);
            t[2 * plane + i] = f32::from(image.data[o]);
        }
    }
    t
}

/// ArcFace-style input: RGB, channels first, (value - 127.5) / 127.5.
/// VERIFY against the AuraFace file at the component review (InsightFace's
/// loader swaps BGR to RGB for these models; ADR 0052, open item 2).
#[must_use]
pub fn arcface_input(aligned: &RgbImage) -> Vec<f32> {
    let plane = aligned.width * aligned.height;
    let mut t = vec![0.0f32; plane * 3];
    for i in 0..plane {
        for c in 0..3 {
            t[c * plane + i] = (f32::from(aligned.data[i * 3 + c]) - 127.5) / 127.5;
        }
    }
    t
}

/// One face in one photo, ready for the family layer.
#[derive(Debug, Clone, PartialEq)]
pub struct Observation {
    pub detection: Detection,
    pub quality: Quality,
    pub good: bool,
    /// Unit length.
    pub embedding: Vec<f32>,
}

/// Finds, aligns and describes every face in `image`. Faces whose points
/// are degenerate or whose embedding is unusable are skipped.
pub fn analyse(
    detector: &mut dyn FaceDetector,
    embedder: &mut dyn FaceEmbedder,
    image: &RgbImage,
    limits: &QualityLimits,
) -> Result<Vec<Observation>, ModelError> {
    let mut out = Vec::new();
    for d in detector.detect(image)? {
        out.extend(describe(embedder, image, d, limits)?);
    }
    Ok(out)
}

/// Aligns and describes one found face; `None`: it is not usable.
pub fn describe(
    embedder: &mut dyn FaceEmbedder,
    image: &RgbImage,
    d: Detection,
    limits: &QualityLimits,
) -> Result<Option<Observation>, ModelError> {
    let Some(crop) = align::align(image, &d.landmarks) else {
        return Ok(None);
    };
    let Some(embedding) = normalise(&embedder.embed(&crop)?) else {
        return Ok(None);
    };
    let quality = Quality::of(&d);
    Ok(Some(Observation {
        detection: d,
        quality,
        good: quality.is_good(limits),
        embedding,
    }))
}

/// Unit-length copy, or `None` for a wrong length, a zero vector or
/// non-numbers.
#[must_use]
pub fn normalise(v: &[f32]) -> Option<Vec<f32>> {
    if v.len() != EMBEDDING_DIM || v.iter().any(|x| !x.is_finite()) {
        return None;
    }
    // In f64: the square of a large number is more than f32 can hold.
    let n = v.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>().sqrt();
    if n <= f64::from(f32::EPSILON) {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)] // at most 1
    Some(v.iter().map(|x| (f64::from(*x) / n) as f32).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::TEMPLATE;

    #[test]
    fn models_match_the_lock_file() {
        let lock = include_str!("../../../image/faces/models.lock");
        for m in [YUNET, AURAFACE] {
            let line = lock
                .lines()
                .find(|l| l.split(' ').next() == Some(m.file))
                .unwrap_or_else(|| panic!("{} missing from models.lock", m.file));
            let f: Vec<&str> = line.split(' ').collect();
            assert_eq!(f[1], m.size.to_string(), "{}", m.file);
            assert_eq!(f[2], m.sha256, "{}", m.file);
            assert_eq!(m.sha256.len(), 64);
        }
        assert_eq!(YUNET.licence, "MIT");
        assert_eq!(AURAFACE.licence, "Apache-2.0");
    }

    #[test]
    fn yunet_input_is_bgr_planes_with_padding() {
        let mut img = RgbImage::filled(33, 2, [0, 0, 0]);
        img.set(1, 1, [10, 20, 30]);
        let (t, pw, ph) = yunet_input(&img);
        assert_eq!((pw, ph), (64, 32));
        let i = pw + 1;
        let plane = pw * ph;
        assert_eq!((t[i], t[plane + i], t[2 * plane + i]), (30.0, 20.0, 10.0));
        assert_eq!(t.len(), plane * 3);
    }

    #[test]
    fn arcface_input_is_rgb_planes_scaled() {
        let img = RgbImage::filled(2, 2, [0, 255, 127]);
        let t = arcface_input(&img);
        assert_eq!(t[0], -1.0);
        assert_eq!(t[4], 1.0);
        assert!((t[8] + 0.0039).abs() < 1e-3);
    }

    #[test]
    fn normalise_rejects_bad_vectors() {
        assert!(normalise(&[1.0; 3]).is_none());
        assert!(normalise(&[0.0; EMBEDDING_DIM]).is_none());
        let mut nan = vec![1.0; EMBEDDING_DIM];
        nan[7] = f32::NAN;
        assert!(normalise(&nan).is_none());
        let v = normalise(&[2.0; EMBEDDING_DIM]).unwrap();
        assert!((v.iter().map(|x| x * x).sum::<f32>() - 1.0).abs() < 1e-5);
    }

    /// Stand-in models: these are NOT YuNet or AuraFace. They only check
    /// that the pipeline wires detection, alignment and embedding together.
    struct OneFace;
    impl FaceDetector for OneFace {
        fn detect(&mut self, _: &RgbImage) -> Result<Vec<Detection>, ModelError> {
            Ok(vec![Detection {
                x: 30.0,
                y: 40.0,
                w: 112.0,
                h: 112.0,
                landmarks: TEMPLATE.map(|p| [p[0] + 30.0, p[1] + 40.0]),
                score: 0.95,
            }])
        }
    }
    struct MeanColour;
    impl FaceEmbedder for MeanColour {
        fn embed(&mut self, aligned: &RgbImage) -> Result<Vec<f32>, ModelError> {
            assert_eq!((aligned.width, aligned.height), (112, 112));
            let m = aligned.data.iter().map(|&v| f32::from(v)).sum::<f32>();
            Ok(vec![m + 1.0; EMBEDDING_DIM])
        }
    }

    #[test]
    fn analyse_runs_detector_alignment_and_embedder() {
        let img = RgbImage::filled(200, 200, [90, 90, 90]);
        let obs = analyse(
            &mut OneFace,
            &mut MeanColour,
            &img,
            &QualityLimits::default(),
        )
        .unwrap();
        assert_eq!(obs.len(), 1);
        assert!(obs[0].good);
        assert_eq!(obs[0].embedding.len(), EMBEDDING_DIM);
    }
}
