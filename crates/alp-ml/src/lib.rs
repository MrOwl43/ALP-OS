// SPDX-License-Identifier: AGPL-3.0-or-later
//! Smart search for the photo archive (ADR 0056).
//!
//! `alp-ml` is a small model server that speaks the part of the photo
//! service's (Immich's) machine-learning protocol that smart search uses:
//! turning a picture or a search text into a SigLIP2 embedding. The photo
//! service does the rest itself: it walks the library, keeps its place when
//! stopped, and stores the embeddings in its own database, which lives in
//! the encrypted index.
//!
//! Without the `onnx` feature this crate has only the parts that need no
//! model, so they can be tested anywhere.

pub mod card;
#[cfg(feature = "onnx")]
pub mod cardcheck;
#[cfg(feature = "onnx")]
pub mod engine;
pub mod health;
pub mod http;
pub mod immich_config;
pub mod models;
pub mod picture;
pub mod prompt;
pub mod protocol;
pub mod search;
pub mod server;
pub mod switch;
pub mod tokenizer;
