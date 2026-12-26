// SPDX-License-Identifier: AGPL-3.0-or-later
//! The smart search switch: what alpd does when it is turned on or off,
//! and the state the screen shows (ADR 0056).
//!
//! alpd owns the steps (it starts units and restarts the photo service);
//! this module only decides them, so the order is in one place and can be
//! tested here.
//!
//! **Before the server starts, a gate is asked** ([`StartGate`]). With no
//! graphics card work the gate always says go ([`NoGate`]). The graphics
//! card work (ADR 0060) plugs in its own gate: while it says
//! [`Gate::Wait`], nothing starts, the switch stays on, and the screen
//! shows the gate's line; alpd asks again later (for example after a
//! driver install) by calling [`plan_on`] again.

use crate::models::{self, Spec};
use serde::{Deserialize, Serialize};

/// Where alpd remembers that smart search is on, in the encrypted index
/// (`/run` is empty after a restart, so "on" is redone at every start).
pub const ENABLED_PATH: &str = "/var/lib/alp-index/alp/ml/enabled";

/// Where alpd remembers which model the photo service last indexed with
/// (its Immich name), to know when a full new run is needed.
pub const MODEL_PATH: &str = "/var/lib/alp-index/alp/ml/model";

/// "stopped" while the person has stopped the scan, "start" when it is to go
/// on and the photo service was not told yet. The photo service keeps its own
/// note only in memory with a copy now and then, so ours is the one that counts.
pub const SCAN_PATH: &str = "/var/lib/alp-index/alp/ml/scan";

/// The file the unit reads (`EnvironmentFile=`).
pub const ENV_PATH: &str = "/run/alp/ml.env";

/// What the gate answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// Start now.
    Go,
    /// Not yet. `key` is a screen text key that says why, for example
    /// "the graphics card driver is being installed".
    Wait { key: String },
}

/// Asked before the model server starts.
pub trait StartGate {
    fn check(&self) -> Gate;
}

/// No gate: always go (smart search on the processor).
pub struct NoGate;

impl StartGate for NoGate {
    fn check(&self) -> Gate {
        Gate::Go
    }
}

/// One thing alpd does, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Write [`ENABLED_PATH`].
    Remember,
    /// Write [`ENV_PATH`] with this text (0644).
    WriteEnv(String),
    /// `systemctl start alp-ml.service`.
    StartServer,
    /// `systemctl stop alp-ml.service`.
    StopServer,
    /// Write the photo service's settings with smart search on or off
    /// (`alp-ml immich-config`, see `docs/plans/0.3-smart-search.md`).
    PhotoSettings { on: bool },
    /// Restart the photo service so it reads them.
    RestartPhotoService,
    /// Start the photo service's smart search run: `all` for every photo
    /// (after a model change), otherwise only photos not done yet.
    Index { all: bool },
    /// Write [`MODEL_PATH`] with this Immich model name.
    RememberModel(String),
    /// Remove [`ENABLED_PATH`].
    Forget,
}

/// What turning on (or redoing "on" at a start) comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// The box cannot run smart search (rating or memory too low).
    Unavailable,
    /// Remember the switch and wait; show this line.
    Wait { key: String },
    /// Do these steps in order; stop at the first that fails.
    Steps(Vec<Step>),
}

/// The text of [`ENV_PATH`]. The server is told the model instead of
/// choosing it again: its unit hides `/proc/meminfo`, so it could not (field
/// report 0.3.4), and it must be the one the photo service asks for.
#[must_use]
pub fn env_file(rating: u8, model: &Spec, memory: u64) -> String {
    let text = if models::keep_text(model, memory) {
        "--keep-text"
    } else {
        ""
    };
    format!(
        "ALP_ML_RATING={rating}\nALP_ML_MODEL={}\nALP_ML_TEXT_ARGS={text}\n",
        model.immich_name
    )
}

/// Turning on. `model` is `models::for_box(rating, memory)`; `last_model`
/// is what [`MODEL_PATH`] holds, if anything; `memory` is MemTotal in bytes.
#[must_use]
pub fn plan_on(
    rating: u8,
    model: Option<&Spec>,
    last_model: Option<&str>,
    memory: u64,
    gate: &dyn StartGate,
) -> Plan {
    let Some(m) = model else {
        return Plan::Unavailable;
    };
    if let Gate::Wait { key } = gate.check() {
        return Plan::Wait { key };
    }
    let all = last_model.is_some_and(|l| l != m.immich_name);
    Plan::Steps(vec![
        Step::Remember,
        Step::WriteEnv(env_file(rating, m, memory)),
        Step::StartServer,
        Step::PhotoSettings { on: true },
        Step::RestartPhotoService,
        Step::Index { all },
        Step::RememberModel(m.immich_name.to_string()),
    ])
}

/// Turning off. The numbers already stored stay in the encrypted index.
#[must_use]
pub fn plan_off() -> Vec<Step> {
    vec![
        Step::Forget,
        Step::PhotoSettings { on: false },
        Step::RestartPhotoService,
        Step::StopServer,
    ]
}

/// Where smart search stands, as alpd's `ml/status` answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Off,
    /// On, but the gate said wait.
    Waiting,
    Starting,
    /// The photo service is going through the photos.
    Indexing,
    Ready,
    Failed,
}

/// alpd's `ml/status` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// False when the box cannot run smart search: the screen shows no
    /// switch.
    pub available: bool,
    /// "small" or "medium" when available.
    #[serde(default)]
    pub model: Option<String>,
    pub on: bool,
    pub phase: Phase,
    /// With `Waiting`: the gate's text key.
    #[serde(default)]
    pub wait: Option<String>,
    /// How many photos can be searched, and how many there are, counted in
    /// the photo service's database.
    #[serde(default)]
    pub done: Option<u64>,
    #[serde(default)]
    pub total: Option<u64>,
    /// With `Ready`: photos that were tried and could not be looked at.
    #[serde(default)]
    pub missing: Option<u64>,
    /// The person stopped the scan. What was looked at can be searched.
    #[serde(default)]
    pub stopped: bool,
    /// Photos an hour lately, while it looks at photos.
    #[serde(default)]
    pub per_hour: Option<u64>,
    /// How long ago a photo was last looked at, in seconds, as far as alpd
    /// saw it.
    #[serde(default)]
    pub last_secs: Option<u64>,
    /// The part whose heat slows it down ("processor", "card"), and its
    /// degrees Celsius.
    #[serde(default)]
    pub hot: Option<(String, i64)>,
    /// With `Failed`: when it is tried again, in seconds.
    #[serde(default)]
    pub again_secs: Option<u64>,
    /// With `Failed`: the model server ended again and again, until systemd
    /// gave it up.
    #[serde(default)]
    pub ended: bool,
}

/// "small" or "medium" for a model.
#[must_use]
pub fn size_name(m: &Spec) -> &'static str {
    if m.immich_name == crate::models::MEDIUM.immich_name {
        "medium"
    } else {
        "small"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{self, MEDIUM, SMALL};

    const MEM: u64 = 8_000_000_000;

    struct Waits;
    impl StartGate for Waits {
        fn check(&self) -> Gate {
            Gate::Wait {
                key: "search3.wait.gpu".into(),
            }
        }
    }

    #[test]
    fn on_starts_the_server_before_the_photo_service_uses_it() {
        let Plan::Steps(s) = plan_on(5, Some(&SMALL), None, MEM, &NoGate) else {
            panic!("expected steps")
        };
        let at = |x: &Step| s.iter().position(|y| y == x).unwrap();
        assert_eq!(s[0], Step::Remember);
        assert!(at(&Step::StartServer) < at(&Step::PhotoSettings { on: true }));
        assert!(at(&Step::PhotoSettings { on: true }) < at(&Step::RestartPhotoService));
        assert!(at(&Step::RestartPhotoService) < at(&Step::Index { all: false }));
        assert_eq!(
            s.last(),
            Some(&Step::RememberModel(SMALL.immich_name.into()))
        );
        assert!(s.contains(&Step::WriteEnv(
            "ALP_ML_RATING=5\nALP_ML_MODEL=ViT-B-16-SigLIP2__webli\nALP_ML_TEXT_ARGS=--keep-text\n".into()
        )));
    }

    #[test]
    fn a_new_model_reindexes_everything() {
        let Plan::Steps(s) = plan_on(8, Some(&MEDIUM), Some(SMALL.immich_name), MEM, &NoGate)
        else {
            panic!()
        };
        assert!(s.contains(&Step::Index { all: true }));
        let Plan::Steps(s) = plan_on(8, Some(&MEDIUM), Some(MEDIUM.immich_name), MEM, &NoGate)
        else {
            panic!()
        };
        assert!(s.contains(&Step::Index { all: false }));
    }

    #[test]
    fn the_gate_holds_the_start_and_weak_boxes_get_nothing() {
        assert_eq!(
            plan_on(8, Some(&MEDIUM), None, MEM, &Waits),
            Plan::Wait {
                key: "search3.wait.gpu".into()
            }
        );
        assert_eq!(
            plan_on(
                8,
                models::for_box(8, 2_000_000_000).as_ref(),
                None,
                MEM,
                &NoGate
            ),
            Plan::Unavailable
        );
    }

    #[test]
    fn off_forgets_first_and_stops_the_server_last() {
        let s = plan_off();
        assert_eq!(s.first(), Some(&Step::Forget));
        assert_eq!(s.last(), Some(&Step::StopServer));
    }

    #[test]
    fn status_reads_and_writes() {
        let st: Status = serde_json::from_str(
            r#"{"available":true,"model":"small","on":true,"phase":"indexing","done":10,"total":200}"#,
        )
        .unwrap();
        assert_eq!(st.phase, Phase::Indexing);
        assert_eq!(st.wait, None);
        let back: Status = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
        assert_eq!(back, st);
        assert_eq!(size_name(&MEDIUM), "medium");
        assert_eq!(size_name(&SMALL), "small");
    }
}
