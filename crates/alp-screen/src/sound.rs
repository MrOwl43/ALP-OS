// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Sound (demo 0.28, ADR 0059): the volume and where the sound
//! plays, without GTK. alpd lists what is connected; nothing here is a
//! choice that would do nothing.

use serde_json::Value;

use crate::i18n::Texts;
use crate::set::has;

/// One press of a volume key.
pub const STEP: i32 = 5;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sound {
    pub volume: Option<u8>,
    /// Ids and names, in the order shown.
    pub outputs: Vec<(String, String)>,
    /// Which one plays.
    pub now: Option<usize>,
}

pub fn offered(w: &Value) -> bool {
    has(w, "sound")
}

/// "HDMI screen (DELL U2415)": the kind in plain words, and what the device
/// calls itself where it says so.
fn name(texts: &Texts, o: &Value) -> String {
    let kind = o["kind"].as_str().unwrap_or("other");
    let word = texts
        .get(&format!("sound.out.{kind}"))
        .unwrap_or_else(|| texts.t("sound.out.other"));
    match o["detail"].as_str().map(str::trim) {
        Some(d) if !d.is_empty() => format!("{word} ({d})"),
        _ => word,
    }
}

impl Sound {
    pub fn from_state(texts: &Texts, w: &Value) -> Self {
        let s = &w["sound"];
        let mut outputs: Vec<(String, String)> = s["outputs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| Some((o["id"].as_str()?.to_string(), name(texts, o))))
            .collect();
        // Two that say the same get a number, so each can be told apart.
        let mut seen = std::collections::HashMap::<String, usize>::new();
        for (_, name) in &mut outputs {
            let n = seen.entry(name.clone()).or_default();
            *n += 1;
            if *n > 1 {
                *name = format!("{name} {n}");
            }
        }
        let now = s["output"]
            .as_str()
            .and_then(|id| outputs.iter().position(|(i, _)| i == id));
        Sound {
            volume: s["volume"].as_u64().and_then(|v| u8::try_from(v).ok()),
            outputs,
            now,
        }
    }
}

/// The volume after a key: louder, quieter, or (`None`) silent and back to
/// what it was (`last`).
pub fn after_key(now: i32, step: Option<i32>, last: i32) -> i32 {
    match step {
        Some(s) => (now + s).clamp(0, 100),
        None if now > 0 => 0,
        None if last > 0 => last.min(100),
        None => STEP,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn texts() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    #[test]
    fn every_output_has_a_name_of_its_own() {
        let w = json!({"features": ["sound"], "sound": {"volume": 35, "output": "b", "outputs": [
            {"id": "a", "kind": "speaker", "detail": ""},
            {"id": "b", "kind": "hdmi", "detail": "DELL U2415"},
            {"id": "c", "kind": "hdmi", "detail": "DELL U2415"},
            {"id": "d", "kind": "something new", "detail": ""},
        ]}});
        assert!(offered(&w));
        let s = Sound::from_state(&texts(), &w);
        let names: Vec<&str> = s.outputs.iter().map(|o| o.1.as_str()).collect();
        assert_eq!(
            names,
            [
                "Built-in speakers",
                "HDMI screen (DELL U2415)",
                "HDMI screen (DELL U2415) 2",
                "Other sound output"
            ]
        );
        assert_eq!((s.now, s.volume), (Some(1), Some(35)));
        for k in [
            "speaker",
            "headphones",
            "hdmi",
            "usb",
            "line",
            "digital",
            "other",
        ] {
            assert!(texts().get(&format!("sound.out.{k}")).is_some(), "{k}");
        }
        assert_eq!(
            Sound::from_state(&texts(), &json!({"sound": null})),
            Sound::default()
        );
    }

    #[test]
    fn the_keys_stop_at_the_ends_and_mute_comes_back() {
        assert_eq!(after_key(98, Some(STEP), 60), 100);
        assert_eq!(after_key(3, Some(-STEP), 60), 0);
        assert_eq!(after_key(40, None, 60), 0);
        assert_eq!(after_key(0, None, 40), 40);
        assert_eq!(after_key(0, None, 0), STEP);
    }
}
