// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the screen shows about the graphics card (ADR 0060), from alpd's
//! `state.gpu`. Pure, so it is tested without a screen; the rows are
//! `src/card_page.rs`.
//!
//! `state.gpu` is `null` without a card, else `{"name", "needs_driver",
//! "phase", "note", "processor", "installed", "picture_ok", "step",
//! "done_bytes", "total_bytes", "download_bytes", "error"}`.

use serde_json::Value;

use crate::home_view::Line;

/// A button of the card's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Install,
    Restart,
    Again,
    Remove,
}

/// What Home says about the card, at most one thing at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Home {
    /// "A graphics card was found": Install, or Not now.
    Found,
    Restart,
    /// Nobody has said yet that the new driver's picture is right.
    Picture,
    Broken,
}

/// The card's row in Settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub name: String,
    /// alpd's word for where it stands ("offer", "installing", "ready", …).
    pub phase: String,
    pub installed: bool,
    /// NVIDIA: a driver is downloaded. AMD: only what search needs.
    pub driver: bool,
    /// A text key and what goes in it.
    pub line: (&'static str, Vec<(&'static str, String)>),
    /// alpd's reason (key, sentence) why the last install failed.
    pub error: Option<(String, String)>,
    pub bar: Option<f64>,
    pub acts: Vec<Act>,
    /// The switch "scan with the processor": shown, and its place.
    pub processor: Option<bool>,
    pub home: Option<Home>,
    /// "0.5": the download in GB.
    pub gb: String,
}

fn percent(v: &Value) -> Option<u64> {
    let (d, a) = (v["done_bytes"].as_u64()?, v["total_bytes"].as_u64()?);
    (a > 0).then(|| (u128::from(d.min(a)) * 100 / u128::from(a)) as u64)
}

/// Reads `state.gpu`. `None`: no card, nothing is shown.
#[must_use]
pub fn parse(v: &Value) -> Option<Card> {
    let name = v["name"].as_str()?.to_string();
    let phase = v["phase"].as_str()?;
    let driver = v["needs_driver"].as_bool().unwrap_or(true);
    let on = |k: &str| v[k].as_bool().unwrap_or(false);
    let (mut line, mut acts, switch) = match phase {
        "not_supported" => ("card3.not_supported", vec![], false),
        "offer" if driver => ("card3.offer", vec![Act::Install], true),
        "offer" => ("card3.offer.amd", vec![Act::Install], true),
        "installing" => (
            match v["step"].as_str() {
                Some("unpack") => "card3.step.unpack",
                Some("model") => "card3.step.model",
                Some("finish") => "card3.step.finish",
                _ => "card3.step.driver",
            },
            vec![],
            false,
        ),
        "refit" => ("card3.refit", vec![Act::Again], true),
        "restart" => ("card3.restart.d", vec![Act::Restart], true),
        "check" => ("card3.check", vec![], false),
        "ready" => ("card3.ready", vec![], true),
        "slower" => ("card3.slower", vec![Act::Again], false),
        "set_aside" => ("card3.set_aside", vec![Act::Again], true),
        "failed" => ("card3.failed", vec![Act::Again], true),
        "processor" => ("card3.processor.on", vec![], true),
        _ => return None,
    };
    if on("installed") && !matches!(phase, "installing" | "check" | "not_supported") {
        acts.push(Act::Remove);
    }
    let mut fill = vec![];
    let mut bar = None;
    if phase == "installing" {
        let n = percent(v);
        // 0.0 is "not known" (the bar moves back and forth), never "0 %".
        bar = Some(n.map_or(0.0, |n| (n as f64 / 100.0).max(0.001)));
        if let Some(n) = n {
            line = match line {
                "card3.step.driver" => "card3.step.driver.n",
                "card3.step.model" => "card3.step.model.n",
                l => l,
            };
            fill.push(("n", n.to_string()));
        }
    }
    let error = v["error"]["key"]
        .as_str()
        .filter(|_| matches!(phase, "offer" | "refit" | "failed"))
        .map(|k| {
            (
                k.to_string(),
                v["error"]["message"].as_str().unwrap_or("").to_string(),
            )
        });
    let home = match phase {
        "installing" | "check" => None,
        // First: a wrong picture must not wait behind anything else.
        _ if v["picture_ok"].as_bool() == Some(false) => Some(Home::Picture),
        "offer" if on("note") => Some(Home::Found),
        "restart" => Some(Home::Restart),
        "set_aside" | "failed" => Some(Home::Broken),
        _ => None,
    };
    let tenths = v["download_bytes"]
        .as_u64()
        .unwrap_or(0)
        .div_ceil(100_000_000)
        .max(1);
    Some(Card {
        name,
        phase: phase.to_string(),
        installed: on("installed"),
        driver,
        line: (line, fill),
        error,
        bar,
        acts,
        processor: switch.then(|| on("processor")),
        home,
        gb: format!("{}.{}", tenths / 10, tenths % 10),
    })
}

/// A button of the card's row beside smart search (demo 0.45).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Install,
    /// Scan with the processor instead.
    Processor,
    Restart,
    Again,
}

/// The card's row beside smart search, in Settings and on Home.
#[derive(Debug, Clone, PartialEq)]
pub struct Beside {
    pub title: Line,
    pub sub: Line,
    pub bar: Option<f64>,
    /// The button, its text key, and whether it is the blue one.
    pub picks: Vec<(Pick, &'static str, bool)>,
}

impl Card {
    /// The card found, and nobody has said yet what to do with it.
    #[must_use]
    pub fn offered(&self) -> bool {
        self.phase == "offer"
    }

    /// What smart search says about the card. `error` is said in the
    /// card's own words elsewhere ([`Card::error`]).
    #[must_use]
    pub fn beside(&self) -> Beside {
        let mut b = Beside {
            title: Line::words(self.name.clone()),
            sub: Line::with(self.line.0, &self.line.1),
            bar: self.bar,
            picks: Vec::new(),
        };
        let install = if self.driver {
            "card3.install"
        } else {
            "card3.setup"
        };
        let processor = (Pick::Processor, "search4.card.processor", false);
        match self.phase.as_str() {
            "offer" => {
                b.title = Line::key(if self.driver {
                    "card3.found"
                } else {
                    "card3.found.amd"
                });
                b.sub = Line::with("search4.card.found", &[("name", self.name.clone())]);
                b.picks = vec![processor, (Pick::Install, install, true)];
            }
            "installing" if self.driver && self.line.0 == "card3.step.driver.n" => {
                b.sub = Line::with("search4.card.driver", &self.line.1);
            }
            // Installed, but the processor was chosen: that switch is under
            // Advanced > Graphics card.
            "processor" if !self.installed => {
                let words = if self.driver {
                    "search4.card.install"
                } else {
                    install
                };
                b.picks = vec![(Pick::Install, words, false)];
            }
            "restart" => {
                b.picks = vec![processor, (Pick::Restart, "card3.restart", true)];
            }
            "refit" | "set_aside" | "failed" => {
                b.picks = vec![processor, (Pick::Again, "card3.again", true)];
            }
            _ => {}
        }
        b
    }
}

/// Every text key the card can use on the screen; the last ones come from
/// alpd as smart search's line (`Phase::wait_key`).
pub const KEYS: &[&str] = &[
    "card3.title",
    "card3.sub",
    "card3.found",
    "card3.found.d",
    "card3.found.amd",
    "card3.install",
    "card3.setup",
    "card3.notnow",
    "card3.remove",
    "card3.again",
    "card3.restart",
    "card3.pw",
    "card3.offer",
    "card3.offer.amd",
    "card3.not_supported",
    "card3.step.driver",
    "card3.step.driver.n",
    "card3.step.unpack",
    "card3.step.model",
    "card3.step.model.n",
    "card3.step.finish",
    "card3.refit",
    "card3.restart.d",
    "card3.check",
    "card3.ready",
    "card3.slower",
    "card3.set_aside",
    "card3.failed",
    "card3.processor.on",
    "card3.use",
    "card3.use.d",
    "card3.danger.title",
    "card3.danger.title.amd",
    "card3.danger.lead",
    "card3.danger.lead.amd",
    "card3.danger.licence",
    "card3.danger.keep",
    "card3.danger.dark",
    "card3.danger.slide",
    "card3.home.restart",
    "card3.home.restart.d",
    "card3.home.picture",
    "card3.home.picture.d",
    "card3.home.picture.yes",
    "card3.home.broken",
    "card3.home.broken.d",
    "card3.home.open",
    "card3.wait.offer",
    "card3.wait.offer.amd",
    "card3.wait.installing",
    "card3.wait.installing.amd",
    "card3.wait.refit",
    "card3.wait.restart",
    "card3.wait.check",
    "card3.wait.failed",
];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn card(phase: &str, more: Value) -> Card {
        let mut v = json!({"name": "NVIDIA GeForce RTX 3050", "needs_driver": true,
            "phase": phase, "note": false, "processor": false, "installed": false,
            "picture_ok": true, "step": null, "done_bytes": null, "total_bytes": null,
            "download_bytes": 498_000_000u64, "error": null});
        for (k, x) in more.as_object().unwrap() {
            v[k] = x.clone();
        }
        parse(&v).unwrap()
    }

    #[test]
    fn no_card_shows_nothing() {
        for v in [
            json!(null),
            json!({}),
            json!({"name": "x", "phase": "none"}),
        ] {
            assert_eq!(parse(&v), None, "{v}");
        }
    }

    #[test]
    fn a_new_card_is_offered_on_home_until_not_now() {
        let c = card("offer", json!({"note": true}));
        assert_eq!(c.home, Some(Home::Found));
        assert_eq!(c.acts, [Act::Install]);
        assert_eq!(c.gb, "0.5");
        // After Not now Settings still offers it, and the processor.
        let c = card("offer", json!({}));
        assert_eq!((c.home, c.processor), (None, Some(false)));
        assert_eq!(c.acts, [Act::Install]);
    }

    #[test]
    fn an_install_shows_what_it_does() {
        let c = card(
            "installing",
            json!({"step": "driver", "done_bytes": 156, "total_bytes": 312}),
        );
        assert_eq!(c.line, ("card3.step.driver.n", vec![("n", "50".into())]));
        assert_eq!(c.bar, Some(0.5));
        assert!(c.acts.is_empty() && c.home.is_none() && c.processor.is_none());
        let c = card("installing", json!({"step": "unpack"}));
        assert_eq!((c.line.0, c.bar), ("card3.step.unpack", Some(0.0)));
    }

    #[test]
    fn beside_smart_search_the_card_is_offered_and_never_a_dead_end() {
        let words: Value =
            serde_json::from_str(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        let b = card("offer", json!({})).beside();
        assert_eq!(b.title.key, "card3.found");
        assert_eq!(
            b.sub.values,
            [("name", "NVIDIA GeForce RTX 3050".to_string())]
        );
        let picks: Vec<Pick> = b.picks.iter().map(|p| p.0).collect();
        assert_eq!(picks, [Pick::Processor, Pick::Install]);
        let b = card(
            "installing",
            json!({"step": "driver", "done_bytes": 1, "total_bytes": 5}),
        )
        .beside();
        assert_eq!((b.sub.key, b.bar), ("search4.card.driver", Some(0.2)));
        let b = card("processor", json!({"processor": true})).beside();
        assert_eq!(b.picks[0].0, Pick::Install);
        let b = card("processor", json!({"installed": true})).beside();
        assert!(b.picks.is_empty());
        for p in [
            "offer",
            "installing",
            "refit",
            "restart",
            "check",
            "ready",
            "slower",
            "set_aside",
            "failed",
            "processor",
            "not_supported",
        ] {
            let c = card(p, json!({}));
            let b = c.beside();
            assert!(words[b.sub.key].is_string(), "{p}: {}", b.sub.key);
            for (_, key, _) in &b.picks {
                assert!(words[*key].is_string(), "{key}");
            }
            // Where the scan waits for a person there is a way on.
            if c.home.is_some() || c.offered() {
                assert!(b.picks.iter().any(|x| x.0 == Pick::Processor), "{p}");
            }
        }
    }

    #[test]
    fn a_failed_install_says_why() {
        for phase in ["offer", "refit", "failed"] {
            let c = card(
                phase,
                json!({"error": {"key": "card.space", "message": "Too little room."}}),
            );
            assert_eq!(
                c.error,
                Some(("card.space".into(), "Too little room.".into())),
                "{phase}"
            );
        }
    }

    #[test]
    fn whatever_is_installed_can_be_removed() {
        for p in [
            "restart",
            "ready",
            "slower",
            "set_aside",
            "failed",
            "processor",
            "refit",
        ] {
            let c = card(p, json!({"installed": true}));
            assert!(c.acts.contains(&Act::Remove), "{p}");
        }
    }

    #[test]
    fn the_scan_never_waits_without_a_way_out() {
        // Every phase that waits for a person offers the processor.
        for p in ["offer", "refit", "restart", "set_aside", "failed"] {
            assert_eq!(card(p, json!({})).processor, Some(false), "{p}");
        }
    }

    #[test]
    fn the_new_picture_is_asked_about_first() {
        let c = card("ready", json!({"installed": true, "picture_ok": false}));
        assert_eq!(c.home, Some(Home::Picture));
        let c = card("failed", json!({"installed": true, "picture_ok": false}));
        assert_eq!(c.home, Some(Home::Picture));
        assert_eq!(card("failed", json!({})).home, Some(Home::Broken));
        assert_eq!(card("restart", json!({})).home, Some(Home::Restart));
    }

    #[test]
    fn every_key_is_in_the_english_texts() {
        let t: Value = serde_json::from_str(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in KEYS {
            assert!(t[*k].is_string(), "{k}");
        }
        let ours = t.as_object().unwrap().keys();
        for k in ours.filter(|k| k.starts_with("card3.")) {
            assert!(KEYS.contains(&k.as_str()), "{k} is used nowhere");
        }
    }
}
