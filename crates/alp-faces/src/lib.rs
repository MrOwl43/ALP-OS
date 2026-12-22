// SPDX-License-Identifier: AGPL-3.0-or-later
//! Face recognition for the family photo archive (ADR 0052).
//!
//! Faces are found by YuNet (MIT) and turned into 512-number "embeddings"
//! by AuraFace (Apache-2.0). The models run behind [`model::FaceDetector`]
//! and [`model::FaceEmbedder`]; the ONNX Runtime backend for them is in
//! [`onnx`] (feature `onnx`, which also builds the `alp-faces` program).
//! The rest does not depend on the model:
//!
//! - [`detect`]: decoding YuNet's raw outputs, overlap removal and a face
//!   quality check (size, score, frontal or side view);
//! - [`align`]: turning the five face points into the 112x112 crop that
//!   ArcFace-style models such as AuraFace expect;
//! - [`family`]: the family layer that closes most of the gap to paid
//!   models: several reference faces per person, "one person once per
//!   photo", photo bursts, family confirmations and questions;
//! - [`store`]: what the family taught the system (names, confirmations),
//!   saved inside the encrypted index, and how a person is deleted.
//!
//! Nothing here leaves the box, and nothing runs unless the family turned
//! face recognition on (ADR 0052, decision 4).

pub mod align;
pub mod detect;
pub mod eval;
pub mod family;
pub mod image;
pub mod immich;
pub mod model;
#[cfg(feature = "onnx")]
pub mod onnx;
pub mod photos;
pub mod review;
pub mod store;

#[cfg(test)]
mod testutil;
