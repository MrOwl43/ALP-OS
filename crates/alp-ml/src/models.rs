// SPDX-License-Identifier: AGPL-3.0-or-later
//! The models smart search can use, pinned by size and SHA-256 (ADR 0056).
//!
//! Each model is known to the photo service by an Immich model name with the
//! same embedding size, so the photo service's own database and search work
//! unchanged. The picture side uses uint8 and the text side uses int8
//! because ONNX Runtime 1.21.1 has no int8 ConvInteger on the processor. The
//! ONNX exports are from Hugging Face's `onnx-community` organisation for
//! Google's SigLIP2 (Apache-2.0).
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
    /// How near a photo has to be to what was typed (`search`), chosen on 160
    /// public photos of 16 topics with `tools/ml/search-cut.py` (ADR 0084).
    pub fits: f32,
    /// The same for the right-to-left script the search knows: the model puts
    /// every photo farther from words in it.
    pub fits_rtl: f32,
    /// Numbers per embedding; must match the photo service's table.
    pub dims: usize,
    pub vision: ModelInfo,
    pub text: ModelInfo,
    pub tokenizer: ModelInfo,
    /// The picture side for a graphics card (ADR 0060): the same model with
    /// half-precision numbers. A card gains nothing from the int8 file: the
    /// steps that make it small run on the processor. Not in the image; the
    /// computer downloads it from [`Spec::card_url`] with the card's driver.
    pub card: ModelInfo,
}

impl Spec {
    /// Where the card's file comes from.
    #[must_use]
    pub fn card_url(&self) -> String {
        let repo = if self.immich_name == MEDIUM.immich_name {
            "siglip2-large-patch16-256-ONNX"
        } else {
            "siglip2-base-patch16-224-ONNX"
        };
        format!(
            "https://huggingface.co/onnx-community/{repo}/resolve/main/onnx/{}",
            self.card.file
        )
    }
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
    fits: 0.030,
    fits_rtl: 0.018,
    dims: 768,
    vision: ModelInfo {
        name: "SigLIP2 base patch16 224, picture side, uint8",
        role: "turns a photo into 768 numbers",
        source: "Hugging Face onnx-community/siglip2-base-patch16-224-ONNX, onnx/vision_model_uint8.onnx",
        licence: SIGLIP2_LICENCE,
        training_data: SIGLIP2_DATA,
        file: "vision_model_uint8.onnx",
        size: 94_553_333,
        sha256: "5f2b401c1a4fc095702a5d45348e17ad46c4f87064085365b43c6e8eaa5c0070",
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
    card: ModelInfo {
        name: "SigLIP2 base patch16 224, picture side, half precision",
        role: "turns a photo into 768 numbers on a graphics card",
        source: "Hugging Face onnx-community/siglip2-base-patch16-224-ONNX, onnx/vision_model_fp16.onnx",
        licence: SIGLIP2_LICENCE,
        training_data: SIGLIP2_DATA,
        file: "vision_model_fp16.onnx",
        size: 186_039_516,
        sha256: "a1959f7bd3993a607e48839f6d01e25b876fe76afda301b028b78eef68aabd95",
    },
};

/// Medium: ratings 7 to 10. About 888 MB more on disk; in the 0.3 image
/// with the small one (owner, ADR 0056).
/// VERIFY that its tokenizer.json is the same file as the small model's
/// (the test task, step 1); if not, pin its own.
pub const MEDIUM: Spec = Spec {
    immich_name: "ViT-L-16-SigLIP2-256__webli",
    dir: "siglip2-large-256",
    side: 256,
    fits: 0.036,
    fits_rtl: 0.022,
    dims: 1024,
    vision: ModelInfo {
        name: "SigLIP2 large patch16 256, picture side, uint8",
        role: "turns a photo into 1024 numbers",
        source: "Hugging Face onnx-community/siglip2-large-patch16-256-ONNX, onnx/vision_model_uint8.onnx",
        licence: SIGLIP2_LICENCE,
        training_data: SIGLIP2_DATA,
        file: "vision_model_uint8.onnx",
        size: 319_618_816,
        sha256: "eac0705a7810a6518359899788c54e5be911be5b06591b47c1a9bfff9996c932",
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
    card: ModelInfo {
        name: "SigLIP2 large patch16 256, picture side, half precision",
        role: "turns a photo into 1024 numbers on a graphics card",
        source: "Hugging Face onnx-community/siglip2-large-patch16-256-ONNX, onnx/vision_model_fp16.onnx",
        licence: SIGLIP2_LICENCE,
        training_data: SIGLIP2_DATA,
        file: "vision_model_fp16.onnx",
        size: 632_433_061,
        sha256: "f7f719385d406bde52e638069d04fc82453deff9df6aad69426375a78450fd1a",
    },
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

/// Least memory for the small model, as the kernel reports it ("4 GB"
/// sold counts from 3.5 GB, as in ADR 0050). Estimate: the photo service
/// and its database take about 1.5 GB, the system and the screen about
/// 1 GB, the small model about 1 GB. VERIFY with the test's memory figures.
pub const SMALL_MIN_MEMORY: u64 = 3_500_000_000;

/// Least memory for the medium model ("8 GB" sold counts from 7.5 GB).
/// Estimate: as above with about 2 GB for the model, and room to spare
/// under the unit's 3 GB cap. VERIFY with the test's memory figures.
pub const MEDIUM_MIN_MEMORY: u64 = 7_500_000_000;

/// The model for this box: the rating's model (ADR 0050 tiers), stepped
/// down when the memory cannot hold it. The rating adds up memory,
/// threads, AVX2 and an SSD, so a 4 GB machine can rate 8; it gets the
/// small model, and a machine under 3.5 GB gets none.
#[must_use]
pub fn for_box(rating: u8, memory_bytes: u64) -> Option<Spec> {
    match for_rating(rating)? {
        s if s.immich_name == MEDIUM.immich_name && memory_bytes >= MEDIUM_MIN_MEMORY => {
            Some(MEDIUM)
        }
        _ if memory_bytes >= SMALL_MIN_MEMORY => Some(SMALL),
        _ => None,
    }
}

/// The model to go on with: the one that looked at the photos so far
/// (`last`, its Immich name), as long as the memory can hold it, else
/// `chosen`. The numbers of one model are of no use to the other: with a new
/// one the photo service throws away all it has and looks at every photo
/// again, for days on a big archive. The rating alone is no reason for that:
/// it moves by one when a disk is plugged in or taken out.
#[must_use]
pub fn keep(chosen: Spec, last: Option<&str>, memory_bytes: u64) -> Spec {
    match last.and_then(by_immich_name) {
        Some(m) if m.immich_name != MEDIUM.immich_name || memory_bytes >= MEDIUM_MIN_MEMORY => m,
        _ => chosen,
    }
}

/// Least memory to keep the small and the medium model's text side loaded
/// (about 0.4 and 0.8 GB, an estimate) also while nobody searches.
const KEEP_TEXT_SMALL: u64 = 7_500_000_000;
const KEEP_TEXT_MEDIUM: u64 = 15_000_000_000;

/// Does the part a search waits for stay loaded on this computer?
#[must_use]
pub fn keep_text(m: &Spec, memory_bytes: u64) -> bool {
    memory_bytes
        >= if m.immich_name == MEDIUM.immich_name {
            KEEP_TEXT_MEDIUM
        } else {
            KEEP_TEXT_SMALL
        }
}

/// MemTotal from `/proc/meminfo` text, in bytes.
#[must_use]
pub fn mem_total(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find(|l| l.starts_with("MemTotal:"))?;
    let mut it = line.split_whitespace().skip(1);
    let kib: u64 = it.next()?.parse().ok()?;
    if it.next() != Some("kB") {
        return None;
    }
    kib.checked_mul(1024)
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
    fn memory_steps_the_model_down() {
        const GB: u64 = 1_000_000_000;
        let name = |r, m| for_box(r, m).map(|s| s.immich_name);
        // Enough memory: the rating decides.
        assert_eq!(name(8, 16 * GB), Some(MEDIUM.immich_name));
        assert_eq!(name(7, 7_600_000_000), Some(MEDIUM.immich_name));
        assert_eq!(name(5, 16 * GB), Some(SMALL.immich_name));
        assert_eq!(name(3, 32 * GB), None);
        // A 4 GB machine rated 8 gets the small model.
        assert_eq!(name(8, 3_900_000_000), Some(SMALL.immich_name));
        // A 2 GB machine rated 7 gets none.
        assert_eq!(name(7, 2 * GB), None);
        assert_eq!(name(4, 3_400_000_000), None);
    }

    #[test]
    fn the_model_stays_unless_the_memory_forbids_it() {
        const GB: u64 = 1_000_000_000;
        let name = |c, l, m| keep(c, l, m).immich_name;
        let (small, medium) = (SMALL.immich_name, MEDIUM.immich_name);
        // A disk was plugged in or taken out: the rating moved over the line.
        assert_eq!(name(MEDIUM, Some(small), 16 * GB), small);
        assert_eq!(name(SMALL, Some(medium), 16 * GB), medium);
        // The archive moved to a computer that cannot hold the medium one.
        assert_eq!(name(SMALL, Some(medium), 4 * GB), small);
        // The first time, and a name from another version.
        assert_eq!(name(MEDIUM, None, 16 * GB), medium);
        assert_eq!(name(MEDIUM, Some("old"), 16 * GB), medium);
        assert!(keep_text(&SMALL, 8 * GB) && !keep_text(&SMALL, 4 * GB));
        assert!(keep_text(&MEDIUM, 16 * GB) && !keep_text(&MEDIUM, 8 * GB));
    }

    #[test]
    fn mem_total_reads_proc_meminfo() {
        let m = "MemTotal:        7999692 kB\nMemFree:  100 kB\n";
        assert_eq!(mem_total(m), Some(7_999_692 * 1024));
        assert_eq!(mem_total("MemFree: 1 kB\n"), None);
        assert_eq!(mem_total("MemTotal: x kB\n"), None);
        assert_eq!(mem_total("MemTotal: 5 MB\n"), None);
    }

    #[test]
    fn pins_look_right() {
        for s in ALL {
            assert_eq!(by_immich_name(s.immich_name).unwrap().dir, s.dir);
            for m in [s.vision, s.text, s.tokenizer, s.card] {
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
    fn the_cards_file_has_its_own_address() {
        assert_eq!(
            SMALL.card_url(),
            "https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/resolve/main/onnx/vision_model_fp16.onnx"
        );
        assert!(MEDIUM.card_url().contains("siglip2-large-patch16-256"));
        for s in ALL {
            assert_ne!(s.card.sha256, s.vision.sha256);
            assert!(s.card.source.contains("onnx/vision_model_fp16.onnx"));
        }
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
