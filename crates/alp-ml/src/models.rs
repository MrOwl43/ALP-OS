// SPDX-License-Identifier: AGPL-3.0-or-later
//! The models smart search can use, pinned by size and SHA-256 (ADR 0056).
//!
//! Each model is known to the photo service by an Immich model name with
//! the same embedding size, so the photo service's own database and search
//! work unchanged. The files are the int8 ONNX exports in Hugging Face's
//! `onnx-community` organisation of Google's SigLIP2 (Apache-2.0).
//!
//! The sizes and SHA-256 values were read from the Hugging Face API for the
//! `main` revision on 2026-12-22. `tools/ml/fetch-models.sh` checks each
//! file against them; the server checks them again before loading.

use alp_faces::model::ModelInfo;

/// Where the image puts the model files (read-only system image).
pub const MODEL_DIR: &str = "/usr/lib/alp/ml";

/// A model the server can serve.
#[derive(Debug, Clone, Copy)]
pub struct Spec {
    /// The name the photo service asks for (Immich's `CLIP_MODEL_INFO`).
    pub immich_name: &'static str,
    /// Sub-directory of [`MODEL_DIR`].
    pub dir: &'static str,
    /// Side of the square picture input.
    pub side: usize,
    /// Numbers per embedding; must match the photo service's table.
    pub dims: usize,
    pub vision: ModelInfo,
    pub text: ModelInfo,
    pub tokenizer: ModelInfo,
}

const SIGLIP2_DATA: &str = "WebLI (Google's web image and text set), per the SigLIP 2 paper";
const SIGLIP2_LICENCE: &str = "Apache-2.0";

/// Gemma's tokenizer as shipped with SigLIP2 base.
const GEMMA_TOKENIZER: ModelInfo = ModelInfo {
    name: "SigLIP2 tokenizer (Gemma, 256k)",
    role: "turns search text into ids",
    source: "Hugging Face onnx-community/siglip2-base-patch16-224-ONNX, tokenizer.json",
    licence: SIGLIP2_LICENCE,
    training_data: "not a trained model",
    file: "tokenizer.json",
    size: 34_363_039,
    sha256: "cb9140fae3ac5122c972d37adf83e1248471a38147ad76f8215c8872c6fd8322",
};

/// Small: ratings 4 to 6 (ADR 0050 tiers). About 412 MB on disk.
pub const SMALL: Spec = Spec {
    immich_name: "ViT-B-16-SigLIP2__webli",
    dir: "siglip2-base-224",
    side: 224,
    dims: 768,
    vision: ModelInfo {
        name: "SigLIP2 base patch16 224, picture side, int8",
        role: "turns a photo into 768 numbers",
        source: "Hugging Face onnx-community/siglip2-base-patch16-224-ONNX, onnx/vision_model_int8.onnx",
        licence: SIGLIP2_LICENCE,
        training_data: SIGLIP2_DATA,
        file: "vision_model_int8.onnx",
        size: 94_553_333,
        sha256: "0dd31785a2713f1113ef2272472165c69d580473dae38d7b47568ac587795e70",
    },
    text: ModelInfo {
        name: "SigLIP2 base patch16 224, text side, int8",
        role: "turns search text into 768 numbers",
        source: "Hugging Face onnx-community/siglip2-base-patch16-224-ONNX, onnx/text_model_int8.onnx",
        licence: SIGLIP2_LICENCE,
        training_data: SIGLIP2_DATA,
        file: "text_model_int8.onnx",
        size: 283_438_275,
        sha256: "3a0603d3a00c05a80a6ded4743c16aaac7b1e62cdcc7e362e7ce418659b96400",
    },
    tokenizer: GEMMA_TOKENIZER,
};

/// Medium: ratings 7 to 10. About 888 MB more on disk. Not in the 0.3
/// image unless the owner decides so (ADR 0056).
/// VERIFY that its tokenizer.json is the same file as the small model's
/// (Gary's test, step 1); if not, pin its own.
pub const MEDIUM: Spec = Spec {
    immich_name: "ViT-L-16-SigLIP2-256__webli",
    dir: "siglip2-large-256",
    side: 256,
    dims: 1024,
    vision: ModelInfo {
        name: "SigLIP2 large patch16 256, picture side, int8",
        role: "turns a photo into 1024 numbers",
        source: "Hugging Face onnx-community/siglip2-large-patch16-256-ONNX, onnx/vision_model_int8.onnx",
        licence: SIGLIP2_LICENCE,
        training_data: SIGLIP2_DATA,
        file: "vision_model_int8.onnx",
        size: 319_618_816,
        sha256: "861d6b698f7390f9d5282a91b06d745ec86fc30f13ff638da84583acc83ed2ba",
    },
    text: ModelInfo {
        name: "SigLIP2 large patch16 256, text side, int8",
        role: "turns search text into 1024 numbers",
        source: "Hugging Face onnx-community/siglip2-large-patch16-256-ONNX, onnx/text_model_int8.onnx",
        licence: SIGLIP2_LICENCE,
        training_data: SIGLIP2_DATA,
        file: "text_model_int8.onnx",
        size: 568_343_664,
        sha256: "e87f841fd9ceca9532f759e976d417374cd20dbe0290eb80203bdd3e001e0ac9",
    },
    tokenizer: GEMMA_TOKENIZER,
};

pub const ALL: [Spec; 2] = [SMALL, MEDIUM];

/// The model for an Immich model name, if this server serves it.
#[must_use]
pub fn by_immich_name(name: &str) -> Option<Spec> {
    ALL.into_iter().find(|s| s.immich_name == name)
}

/// The model for a hardware rating (ADR 0050 tiers): none below 4,
/// small for 4 to 6, medium for 7 and up.
#[must_use]
pub fn for_rating(rating: u8) -> Option<Spec> {
    match rating {
        0..=3 => None,
        4..=6 => Some(SMALL),
        _ => Some(MEDIUM),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_follow_adr_0050() {
        assert!(for_rating(2).is_none());
        assert!(for_rating(3).is_none());
        assert_eq!(for_rating(4).unwrap().immich_name, SMALL.immich_name);
        assert_eq!(for_rating(6).unwrap().immich_name, SMALL.immich_name);
        assert_eq!(for_rating(7).unwrap().immich_name, MEDIUM.immich_name);
        assert_eq!(for_rating(10).unwrap().immich_name, MEDIUM.immich_name);
    }

    #[test]
    fn pins_look_right() {
        for s in ALL {
            assert_eq!(by_immich_name(s.immich_name).unwrap().dir, s.dir);
            for m in [s.vision, s.text, s.tokenizer] {
                assert_eq!(m.sha256.len(), 64, "{}", m.name);
                assert!(
                    m.sha256
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                );
                assert!(m.size > 1_000_000, "{}", m.name);
            }
        }
        assert!(by_immich_name("ViT-B-32__openai").is_none());
    }

    #[test]
    fn models_lock_matches() {
        let lock = include_str!("../../../image/ml/models.lock");
        let rows: Vec<Vec<&str>> = lock
            .lines()
            .filter(|l| !l.trim_start().starts_with('#') && !l.trim().is_empty())
            .map(|l| l.split_whitespace().collect())
            .collect();
        assert_eq!(rows.len(), 6);
        for (tier, s) in [("small", SMALL), ("medium", MEDIUM)] {
            for m in [s.vision, s.text, s.tokenizer] {
                let path = format!("{}/{}", s.dir, m.file);
                let row = rows
                    .iter()
                    .find(|r| r[1] == path)
                    .unwrap_or_else(|| panic!("{path} missing from models.lock"));
                assert_eq!(row[0], tier, "{path}");
                assert_eq!(row[2], m.size.to_string(), "{path}");
                assert_eq!(row[3], m.sha256, "{path}");
                assert!(
                    row[4].starts_with("https://huggingface.co/onnx-community/"),
                    "{path}"
                );
                assert!(row[4].ends_with(m.file), "{path}");
            }
        }
    }
}
