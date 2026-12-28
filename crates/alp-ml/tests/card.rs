// SPDX-License-Identifier: AGPL-3.0-or-later
//! The graphics card path (ADR 0060) with a stand-in model (NOT SigLIP2)
//! made by `tools/ml/make-card-standin.py <dir>/standin`. Any Vulkan device
//! will do, also Mesa's software one, which proves the way through Vulkan
//! and the numbers, never the speed. Run with
//! `ALP_ML_CARD_RUNTIME=<WebGPU build of libonnxruntime.so>
//! ALP_ML_CARD_STANDIN=<dir> cargo test -p alp-ml --features onnx --test
//! card -- --ignored --test-threads=1`, with `ALP_ML_CARD_PHOTO` a JPEG.
//!
//! Mesa's software Vulkan (llvmpipe) finds the maths functions it calls in
//! the program itself, and a Rust program has none to offer: it then jumps
//! to nothing and crashes. Put `LD_PRELOAD=libm.so.6` before the command.
//! A real card's driver brings its own.
#![cfg(feature = "onnx")]

use alp_faces::model::ModelInfo;
use alp_ml::card::{SAME, Status};
use alp_ml::cardcheck;
use alp_ml::engine::Onnx;
use alp_ml::models::Spec;
use alp_ml::protocol::Engine;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn pin(dir: &Path, file: &'static str) -> ModelInfo {
    use bitcoin_hashes::{Hash, sha256};
    let bytes = std::fs::read(dir.join("standin").join(file)).unwrap();
    let sha: &'static str = Box::leak(sha256::Hash::hash(&bytes).to_string().into_boxed_str());
    ModelInfo {
        name: "stand-in",
        role: "test",
        source: "tools/ml/make-card-standin.py",
        licence: "AGPL-3.0-or-later",
        training_data: "none",
        file,
        size: bytes.len() as u64,
        sha256: sha,
    }
}

fn setup() -> (PathBuf, Spec) {
    let dir = PathBuf::from(std::env::var("ALP_ML_CARD_STANDIN").unwrap());
    alp_faces::onnx::init(&std::env::var("ALP_ML_CARD_RUNTIME").unwrap()).unwrap();
    let full = pin(&dir, "full.onnx");
    let spec = Spec {
        immich_name: "standin",
        dir: "standin",
        side: 224,
        fits: 0.03,
        fits_rtl: 0.03,
        dims: 768,
        vision: full,
        text: full,
        tokenizer: full,
        card: pin(&dir, "half.onnx"),
    };
    (dir, spec)
}

/// Any small JPEG, for example `red.jpg` of `tools/ml/make-fake-models.py`.
fn photo() -> Vec<u8> {
    std::fs::read(std::env::var("ALP_ML_CARD_PHOTO").unwrap()).unwrap()
}

#[test]
#[ignore = "needs a Vulkan device, the WebGPU runtime and the stand-in"]
fn the_card_gives_the_processors_numbers() {
    let (dir, spec) = setup();
    let c = cardcheck::check(&dir, &dir, &spec, 4);
    eprintln!("{}", serde_json::to_string(&c).unwrap());
    assert!(c.same.unwrap() >= SAME, "{c:?}");
    // Mesa's software Vulkan is slower than the processor itself.
    assert!(c.ok || c.reason.as_deref() == Some("slower"), "{c:?}");
}

#[test]
#[ignore = "needs a Vulkan device, the WebGPU runtime and the stand-in"]
fn photos_go_to_the_card_and_a_lost_card_costs_none() {
    let (dir, spec) = setup();
    let status = std::env::temp_dir().join(format!("alp-ml-card-{}", std::process::id()));
    let _ = std::fs::remove_file(&status);
    let says = || Status::parse(&std::fs::read_to_string(&status).unwrap()).unwrap();
    let jpg = photo();

    let mut on_card = Onnx::new(dir.clone(), 4, Duration::from_secs(600), vec![spec]);
    let _watch = on_card.with_card(dir.clone(), Some(status.clone()));
    let (a, ..) = on_card.image("standin", &jpg).unwrap();
    assert_eq!(says(), Status::Card);

    let mut processor = Onnx::new(dir.clone(), 4, Duration::from_secs(600), vec![spec]);
    let (b, ..) = processor.image("standin", &jpg).unwrap();
    assert_eq!((a.len(), b.len()), (spec.dims, spec.dims));
    let same: f32 = a.iter().zip(&b).map(|(x, y)| x * y).sum();
    assert!(same >= SAME, "{same}");

    // The card's file is gone (a stand-in for a card that fails): the photo
    // still gets the processor's numbers, and the file says so.
    let mut lost = Onnx::new(dir.clone(), 4, Duration::from_secs(600), vec![spec]);
    let _watch = lost.with_card(dir.join("nothing-here"), Some(status.clone()));
    let (c, ..) = lost.image("standin", &jpg).unwrap();
    assert_eq!(c, b);
    assert!(matches!(says(), Status::Processor(_)));
    std::fs::remove_file(&status).unwrap();
}
