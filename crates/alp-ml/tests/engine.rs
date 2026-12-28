// SPDX-License-Identifier: AGPL-3.0-or-later
//! Glue test with stand-in models (NOT SigLIP2), made by
//! `tools/ml/make-fake-models.py`. Run with
//! `ORT_DYLIB_PATH=<libonnxruntime.so> ALP_ML_FAKE_MODELS=<dir>
//! cargo test -p alp-ml --features onnx --test engine -- --ignored`.
#![cfg(feature = "onnx")]

use alp_faces::model::ModelInfo;
use alp_ml::engine::Onnx;
use alp_ml::models::Spec;
use alp_ml::protocol::{Engine, EngineError};
use std::path::PathBuf;
use std::time::Duration;

fn pin(dir: &std::path::Path, file: &'static str) -> ModelInfo {
    use bitcoin_hashes::{Hash, sha256};
    let bytes = std::fs::read(dir.join("fake").join(file)).unwrap();
    let sha: &'static str = Box::leak(sha256::Hash::hash(&bytes).to_string().into_boxed_str());
    ModelInfo {
        name: "stand-in",
        role: "test",
        source: "tools/ml/make-fake-models.py",
        licence: "AGPL-3.0-or-later",
        training_data: "none",
        file,
        size: bytes.len() as u64,
        sha256: sha,
    }
}

#[test]
#[ignore = "needs ONNX Runtime and the stand-in models"]
fn runs_stand_in_models_through_onnx_runtime() {
    // The script writes into <dir>; the engine expects <models>/<spec.dir>.
    let dir = PathBuf::from(std::env::var("ALP_ML_FAKE_MODELS").unwrap());
    let models = dir.parent().unwrap().to_path_buf();
    assert_eq!(
        dir.file_name().unwrap(),
        "fake",
        "put the stand-ins in a folder called fake"
    );
    alp_faces::onnx::init(&std::env::var("ORT_DYLIB_PATH").unwrap()).unwrap();
    let spec = Spec {
        immich_name: "fake",
        dir: "fake",
        side: 32,
        fits: 0.03,
        fits_rtl: 0.03,
        dims: 8,
        vision: pin(&models, "vision.onnx"),
        text: pin(&models, "text.onnx"),
        tokenizer: pin(&models, "tokenizer.json"),
        card: pin(&models, "vision.onnx"),
    };
    let mut e = Onnx::new(models, 1, Duration::from_secs(0), vec![spec]);

    // "dog" -> [265 "dog", 1 <eos>, 0, ...]; the fake model returns the
    // first 8 ids, scaled to length 1.
    let v = e.text("fake", "Dog").unwrap();
    assert_eq!(v.len(), spec.dims);
    let n = (265f32 * 265.0 + 1.0).sqrt();
    assert!(
        (v[0] - 265.0 / n).abs() < 1e-5 && (v[1] - 1.0 / n).abs() < 1e-5,
        "{v:?}"
    );

    // A red picture: red averages to about 1, green and blue to about -1.
    let red = std::fs::read(dir.join("red.jpg")).unwrap();
    let (p, h, w) = e.image("fake", &red).unwrap();
    assert_eq!((h, w), (30, 40));
    assert!(p[0] > 0.5 && p[1] < -0.5 && p[2] < -0.5, "{p:?}");
    // A broken picture is refused as bad input, not a crash.
    assert!(matches!(
        e.image("fake", b"not a jpeg"),
        Err(EngineError::BadInput(_))
    ));
    assert!(matches!(
        e.text("other", "dog"),
        Err(EngineError::UnknownModel(_))
    ));

    // With an idle time of zero, unloading drops the models, and the next
    // call loads them again.
    e.unload_idle();
    assert_eq!(e.text("fake", "dog").unwrap(), v);
}
