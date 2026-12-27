// SPDX-License-Identifier: AGPL-3.0-or-later
//! The photo service's machine-learning settings for this box.
//!
//! The image ships `/usr/share/alp/immich/immich.json` with all machine
//! learning off. When smart search is on, the settings file the photo
//! service reads is that file with the `machineLearning` part set by
//! [`apply`]: smart search on with the model for the box's rating, served
//! by `alp-ml`; faces, duplicates and text in pictures stay off (faces are
//! `alp-faces`' job, ADR 0052).
//!
//! Changing the model means the photo service has to work through the
//! whole library again (the old numbers mean nothing to the new model).

use crate::models::Spec;
use serde_json::{Value, json};

/// Where the photo service reaches `alp-ml`. VERIFY in the wiring: the
/// photo service runs in a pod with its own network (see the wiring list
/// in docs/plans/0.3-smart-search.md).
pub const DEFAULT_URL: &str = "http://127.0.0.1:3003";

/// Sets the machine-learning part of `config` (the photo service's whole
/// settings object). `model` None turns all machine learning off.
/// An error leaves it as it was.
pub fn apply(config: &mut Value, model: Option<&Spec>, url: &str) -> Result<(), String> {
    let mut new = config.clone();
    set(&mut new, model, url)?;
    *config = new;
    Ok(())
}

fn set(config: &mut Value, model: Option<&Spec>, url: &str) -> Result<(), String> {
    let root = config
        .as_object_mut()
        .ok_or("the photo service's settings are not an object")?;
    let ml = root
        .entry("machineLearning")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("machineLearning is not an object")?;
    let on = model.is_some();
    ml.insert("enabled".into(), Value::Bool(on));
    ml.insert("urls".into(), json!([url]));
    let checks = ml
        .entry("availabilityChecks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("availabilityChecks is not an object")?;
    checks.insert("enabled".into(), Value::Bool(on));
    checks.entry("interval").or_insert(json!(30000));
    checks.entry("timeout").or_insert(json!(2000));
    let clip = ml
        .entry("clip")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("clip is not an object")?;
    clip.insert("enabled".into(), Value::Bool(on));
    if let Some(m) = model {
        clip.insert("modelName".into(), Value::String(m.immich_name.into()));
    }
    for off in ["duplicateDetection", "facialRecognition", "ocr"] {
        let part = ml
            .entry(off)
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| format!("{off} is not an object"))?;
        part.insert("enabled".into(), Value::Bool(false));
    }
    // One picture at a time, at low priority (alp-ml also runs idle-only).
    let job = root
        .entry("job")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("job is not an object")?;
    job.entry("smartSearch")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("smartSearch is not an object")?
        .insert("concurrency".into(), json!(1));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models;

    fn shipped() -> Value {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../image/extra/usr/share/alp/immich/immich.json"
        );
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn what_it_does_not_know_stays() {
        let mut c = json!({"job": {"smartSearch": {"concurrency": 4, "other": 7}}});
        apply(&mut c, None, DEFAULT_URL).unwrap();
        assert_eq!(
            c["job"]["smartSearch"],
            json!({"concurrency": 1, "other": 7})
        );
        let mut bad = json!({"job": 3});
        assert!(apply(&mut bad, None, DEFAULT_URL).is_err());
        assert_eq!(bad, json!({"job": 3}));
    }

    #[test]
    fn small_tier_turns_on_smart_search_only() {
        let mut c = shipped();
        let before = c.clone();
        apply(&mut c, models::for_rating(5).as_ref(), DEFAULT_URL).unwrap();
        let ml = &c["machineLearning"];
        assert_eq!(ml["enabled"], true);
        assert_eq!(ml["urls"], json!([DEFAULT_URL]));
        assert_eq!(ml["availabilityChecks"]["enabled"], true);
        assert_eq!(
            ml["clip"],
            json!({"enabled": true, "modelName": "ViT-B-16-SigLIP2__webli"})
        );
        for off in ["duplicateDetection", "facialRecognition", "ocr"] {
            assert_eq!(ml[off]["enabled"], false, "{off}");
        }
        assert_eq!(c["job"]["smartSearch"]["concurrency"], 1);
        // Everything outside machine learning is left as shipped.
        for (k, v) in before.as_object().unwrap() {
            if k != "machineLearning" && k != "job" {
                assert_eq!(&c[k], v, "{k}");
            }
        }
        assert_eq!(
            c["job"]["thumbnailGeneration"],
            before["job"]["thumbnailGeneration"]
        );
    }

    #[test]
    fn low_ratings_and_off_leave_it_all_off() {
        let mut c = shipped();
        apply(&mut c, models::for_rating(3).as_ref(), DEFAULT_URL).unwrap();
        assert_eq!(c["machineLearning"]["enabled"], false);
        assert_eq!(c["machineLearning"]["clip"]["enabled"], false);
        assert_eq!(c["machineLearning"]["availabilityChecks"]["enabled"], false);
    }

    #[test]
    fn medium_and_bad_settings() {
        let mut c = json!({});
        apply(&mut c, Some(&models::MEDIUM), "http://x:1").unwrap();
        assert_eq!(
            c["machineLearning"]["clip"]["modelName"],
            "ViT-L-16-SigLIP2-256__webli"
        );
        assert!(apply(&mut json!([]), None, DEFAULT_URL).is_err());
        assert!(apply(&mut json!({"machineLearning": 1}), None, DEFAULT_URL).is_err());
    }
}
