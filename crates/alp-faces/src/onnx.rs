// SPDX-License-Identifier: AGPL-3.0-or-later
//! YuNet and AuraFace on ONNX Runtime (feature `onnx`).
//!
//! ONNX Runtime is opened at run time (`ort`'s `load-dynamic`): on the box
//! that is Debian trixie's `libonnxruntime1.21`; nothing is downloaded at
//! build or run time. Model files are checked against their pinned size and
//! SHA-256 before they are handed to the runtime, and are loaded from
//! memory, so a file swapped after the check is never used.

use crate::detect::{self, Detection, YunetOutputs};
use crate::image;
use crate::model::{self, FaceDetector, FaceEmbedder, ModelError, ModelInfo, RgbImage};
use bitcoin_hashes::{Hash, sha256};
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use std::path::Path;

/// The runtime library's name on Debian trixie (package libonnxruntime1.21).
/// VERIFY the exact file name in the image manifest.
pub const DEFAULT_RUNTIME: &str = "libonnxruntime.so.1.21";

/// Side of the square YuNet input. Photos are shrunk to fit and padded.
pub const DETECT_SIDE: usize = 640;

fn err(e: impl std::fmt::Display) -> ModelError {
    ModelError(e.to_string())
}

/// Opens ONNX Runtime from `library` (a path or a name the loader finds).
/// Call once, before loading a model.
pub fn init(library: &str) -> Result<(), ModelError> {
    // False: a runtime was already opened (a second call); it stays.
    ort::init_from(library)
        .map_err(err)?
        .with_name("alp-faces")
        .commit();
    // `ort` gives the runtime back when the program ends. By then a runtime
    // opened at run time has already ended itself, and that crashed every
    // run after its work was done (field report 0.3.6: "failed" each time).
    // One more owner, for good: the kernel takes it all back.
    std::mem::forget(ort::environment::Environment::current().map_err(err)?);
    Ok(())
}

/// Reads a model file and checks it against `info`. Returns the bytes.
pub fn read_checked(path: &Path, info: &ModelInfo) -> Result<Vec<u8>, ModelError> {
    // One byte more than expected tells a longer file, whatever its size.
    let bytes = image::read_up_to(path, info.size.saturating_add(1)).map_err(ModelError)?;
    if bytes.len() as u64 != info.size {
        return Err(ModelError(format!(
            "{}: {} bytes, expected {} ({})",
            path.display(),
            bytes.len(),
            info.size,
            info.name
        )));
    }
    let got = sha256::Hash::hash(&bytes).to_string();
    if got != info.sha256 {
        return Err(ModelError(format!(
            "{}: SHA-256 {got} does not match {}",
            path.display(),
            info.name
        )));
    }
    Ok(bytes)
}

fn session(bytes: &[u8], threads: usize) -> Result<Session, ModelError> {
    Session::builder()
        .map_err(err)?
        .with_optimization_level(GraphOptimizationLevel::All)
        .map_err(err)?
        .with_intra_threads(threads.max(1))
        .map_err(err)?
        .with_inter_threads(1)
        .map_err(err)?
        .commit_from_memory(bytes)
        .map_err(err)
}

/// YuNet face finder.
pub struct Yunet {
    session: Session,
    pub score_threshold: f32,
    pub nms_threshold: f32,
    pub top_k: usize,
}

impl Yunet {
    /// Loads and checks `<dir>/<file>`.
    pub fn load(dir: &Path, threads: usize) -> Result<Self, ModelError> {
        let bytes = read_checked(&dir.join(model::YUNET.file), &model::YUNET)?;
        Self::from_bytes(&bytes, threads)
    }

    fn from_bytes(bytes: &[u8], threads: usize) -> Result<Self, ModelError> {
        Ok(Self {
            session: session(bytes, threads)?,
            // OpenCV's defaults for FaceDetectorYN.
            score_threshold: 0.9,
            nms_threshold: 0.3,
            top_k: 5000,
        })
    }
}

impl FaceDetector for Yunet {
    fn detect(&mut self, img: &RgbImage) -> Result<Vec<Detection>, ModelError> {
        let (small, back) = image::fit(img, DETECT_SIDE);
        let (pw, ph) = (DETECT_SIDE, DETECT_SIDE);
        let input = model::bgr_planes(&small, pw, ph);
        let tensor = Tensor::from_array(([1usize, 3, ph, pw], input)).map_err(err)?;
        let out = self.session.run(ort::inputs![tensor]).map_err(err)?;
        let get = |name: &str| -> Result<&[f32], ModelError> {
            let v = out
                .get(name)
                .ok_or_else(|| ModelError(format!("YuNet has no output {name}")))?;
            v.try_extract_tensor::<f32>().map(|(_, d)| d).map_err(err)
        };
        let outputs = YunetOutputs {
            cls: [get("cls_8")?, get("cls_16")?, get("cls_32")?],
            obj: [get("obj_8")?, get("obj_16")?, get("obj_32")?],
            bbox: [get("bbox_8")?, get("bbox_16")?, get("bbox_32")?],
            kps: [get("kps_8")?, get("kps_16")?, get("kps_32")?],
        };
        let found = detect::decode_yunet(&outputs, pw, ph, self.score_threshold).map_err(err)?;
        // Anything centred in the padding goes first: it must not hide a
        // face beside it. Then back to the photo's own size.
        let found = found
            .into_iter()
            .filter(|d| {
                d.x + d.w / 2.0 < small.width as f32 && d.y + d.h / 2.0 < small.height as f32
            })
            .collect();
        Ok(detect::nms(found, self.nms_threshold, self.top_k)
            .into_iter()
            .map(|d| d.scaled(back))
            .collect())
    }
}

/// AuraFace recogniser.
pub struct AuraFace {
    session: Session,
}

impl AuraFace {
    /// Loads and checks `<dir>/<file>`.
    pub fn load(dir: &Path, threads: usize) -> Result<Self, ModelError> {
        let bytes = read_checked(&dir.join(model::AURAFACE.file), &model::AURAFACE)?;
        Self::from_bytes(&bytes, threads)
    }

    fn from_bytes(bytes: &[u8], threads: usize) -> Result<Self, ModelError> {
        Ok(Self {
            session: session(bytes, threads)?,
        })
    }
}

impl FaceEmbedder for AuraFace {
    fn embed(&mut self, aligned: &RgbImage) -> Result<Vec<f32>, ModelError> {
        let input = model::arcface_input(aligned);
        let tensor =
            Tensor::from_array(([1usize, 3, aligned.height, aligned.width], input)).map_err(err)?;
        let out = self.session.run(ort::inputs![tensor]).map_err(err)?;
        let (_, v) = out
            .iter()
            .next()
            .ok_or_else(|| ModelError("AuraFace gave no output".into()))?;
        let (_, data) = v.try_extract_tensor::<f32>().map_err(err)?;
        Ok(data.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_file_is_refused_before_loading() {
        let dir = std::env::temp_dir().join(format!("alp-faces-onnx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(model::YUNET.file);
        std::fs::write(&p, b"not a model").unwrap();
        let e = read_checked(&p, &model::YUNET).unwrap_err();
        assert!(e.0.contains("expected 232589"), "{e}");
        // Right size, wrong content.
        std::fs::write(&p, vec![0u8; 232_589]).unwrap();
        let e = read_checked(&p, &model::YUNET).unwrap_err();
        assert!(e.0.contains("does not match"), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sha256_is_plain_hex() {
        let h = sha256::Hash::hash(b"abc").to_string();
        assert_eq!(
            h,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// Glue test with stand-in models (NOT YuNet or AuraFace), made by
    /// `tools/faces/make-fake-models.py`. Run with
    /// `ORT_DYLIB_PATH=<libonnxruntime.so> ALP_FACES_FAKE_MODELS=<dir>
    /// cargo test -p alp-faces --features onnx -- --ignored`.
    #[test]
    #[ignore = "needs ONNX Runtime and the stand-in models"]
    fn runs_models_through_onnx_runtime() {
        let dir = std::path::PathBuf::from(std::env::var("ALP_FACES_FAKE_MODELS").unwrap());
        init(&std::env::var("ORT_DYLIB_PATH").unwrap()).unwrap();
        let mut det =
            Yunet::from_bytes(&std::fs::read(dir.join("fake_yunet.onnx")).unwrap(), 1).unwrap();
        let mut emb =
            AuraFace::from_bytes(&std::fs::read(dir.join("fake_auraface.onnx")).unwrap(), 1)
                .unwrap();
        // A 1280x1280 photo is shrunk by 2: the fake face at stride-16 cell
        // (row 10, column 20) has its centre at (328, 168) in detector pixels.
        let img = RgbImage::filled(1280, 1280, [100, 150, 200]);
        let faces = det.detect(&img).unwrap();
        assert_eq!(faces.len(), 1);
        let f = faces[0];
        assert!(((f.x + f.w / 2.0) - 656.0).abs() < 0.01, "{f:?}");
        assert!(((f.y + f.h / 2.0) - 336.0).abs() < 0.01, "{f:?}");
        assert!((f.w - 128.0).abs() < 0.01 && (f.score - 1.0).abs() < 1e-6);
        let crop = crate::align::align(&img, &f.landmarks).unwrap();
        let v = emb.embed(&crop).unwrap();
        assert_eq!(v.len(), model::EMBEDDING_DIM);
    }
}
