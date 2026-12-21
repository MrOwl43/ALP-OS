// SPDX-License-Identifier: AGPL-3.0-or-later

//! Every reader in `set.rs` that takes alpd's JSON gets odd input (empty
//! object, wrong types, missing keys, huge numbers, nested nulls) and must
//! never panic (batch K89 task K3, local model; reviewed and widened).

use alp_screen::set;
use serde_json::{Value, json};

/// Odd answers, at the top and inside the parts the readers look at.
fn odd() -> Vec<Value> {
    let mut v = vec![
        json!(null),
        json!({}),
        json!([]),
        json!([1, 2]),
        json!("text"),
        json!(true),
        json!(-1),
        json!(u64::MAX),
        json!(f64::MAX),
        json!(1e300),
    ];
    let parts = [
        "features",
        "modes",
        "time",
        "chain",
        "console",
        "reminders",
        "disks",
        "estimate",
        "jobs",
        "entries",
        "media",
        "warnings",
        "archive",
        "reset",
        "phone",
        "lock",
        "immich",
        "network",
        "index",
        "setup",
        "pool",
        "items",
        "devices",
    ];
    let bad = [
        json!(null),
        json!("x"),
        json!(-5),
        json!(u64::MAX),
        json!(1.5e300),
        json!([null, 1, "a", {}]),
        json!({"name": 3, "size": "big", "state": [], "key": {}}),
    ];
    for p in parts {
        for b in &bad {
            v.push(json!({ p: b }));
            v.push(json!({ p: [b] }));
        }
    }
    v
}

#[test]
fn readers_never_panic_on_odd_answers() {
    for w in odd() {
        let _ = set::has(&w, "some.feature");
        let _ = set::modes(&w);
        let _ = set::revert_in(&w);
        let _ = set::chain_member(&w);
        let _ = set::home_hidden(&w);
        let _ = set::reminders(&w);
        let _ = set::disks(&w);
        let _ = set::estimate(&w);
        let _ = set::job(&w, "nonexistent");
        let _ = set::job(&w, "");
        let _ = set::reset_running(&w);
        let _ = set::listing(&w);
        let _ = set::media(&w);
        let _ = set::warnings(&w);
        let _ = set::reset_erases(&w);
        let _ = set::reset_last(&w);
        let _ = set::missing_disks(&w);
        let _ = set::needs_you(&w);
    }
}

#[test]
fn an_empty_answer_gives_empty_lists() {
    let w = json!({});
    assert!(set::disks(&w).is_empty());
    assert!(set::media(&w).is_empty());
    assert!(set::home_hidden(&w).is_empty());
    assert!(!set::chain_member(&w));
    assert!(!set::reset_running(&w));
    assert_eq!(set::job(&w, "x"), None);
}
