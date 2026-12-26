// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the model server says about itself (`GET /status`).
//!
//! `/ping` only says that the program runs. A damaged or missing model file
//! was found with the first photo or search, long after alpd had told the
//! person that search works. So the server checks its files as it starts, and
//! alpd waits for [`Files::Ok`].

use serde::{Deserialize, Serialize};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The model's files (size and SHA-256).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Files {
    #[default]
    Checking,
    Ok,
    Bad,
}

/// The answer to `GET /status`. No photo, name or search text is in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub files: Files,
    /// Photos and searches answered since it started.
    #[serde(default)]
    pub answered: u64,
    /// Those that the model could not do.
    #[serde(default)]
    pub failed: u64,
    /// Why the files are bad, or why the last one of `failed` failed.
    #[serde(default)]
    pub error: Option<String>,
}

/// Kept beside the models, so that it can be asked while they work.
#[derive(Debug, Default)]
pub struct Health(Mutex<Report>);

impl Health {
    fn lock(&self) -> MutexGuard<'_, Report> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn report(&self) -> Report {
        self.lock().clone()
    }

    pub fn checked(&self, r: Result<(), String>) {
        let mut g = self.lock();
        match r {
            Ok(()) => g.files = Files::Ok,
            Err(e) => {
                g.files = Files::Bad;
                g.error = Some(e);
            }
        }
    }

    /// One `/predict` was answered with this status and body.
    pub(crate) fn answered(&self, status: u16, body: &[u8]) {
        let mut g = self.lock();
        match status {
            200 => g.answered += 1,
            500.. => {
                g.failed += 1;
                g.error = serde_json::from_slice::<serde_json::Value>(body)
                    .ok()
                    .and_then(|v| v["detail"].as_str().map(str::to_string));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_tells_what_happened() {
        let h = Health::default();
        assert_eq!(h.report().files, Files::Checking);
        h.checked(Ok(()));
        h.answered(200, b"{}");
        h.answered(400, b"{\"detail\":\"no picture\"}");
        h.answered(500, b"{\"detail\":\"no room\"}");
        let r = h.report();
        assert_eq!((r.files, r.answered, r.failed), (Files::Ok, 1, 1));
        assert_eq!(r.error.as_deref(), Some("no room"));
        h.checked(Err("vision.onnx: 3 bytes".into()));
        let text = serde_json::to_string(&h.report()).unwrap();
        assert!(text.contains(r#""files":"bad""#), "{text}");
        assert_eq!(serde_json::from_str::<Report>(&text).unwrap(), h.report());
    }
}
