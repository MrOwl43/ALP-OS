// SPDX-License-Identifier: AGPL-3.0-or-later
//! The list behind "Computer" in "More options": the parts of this computer
//! in the demo's order, and what is wrong with one of them.

use crate::about::gb;
use crate::i18n::Texts;
use crate::start::{self, Check};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    pub says: String,
    pub wrong: bool,
}

/// The rows that have something to say. A check that failed always has one:
/// its own, where the demo has none for it.
pub fn rows(w: &Value, t: &Texts) -> Vec<Row> {
    let (mut checks, _) = start::checks(w);
    if checks.is_empty() {
        return Vec::new();
    }
    let sp = &w["hardware"]["specs"];
    let (first, second) = disks(sp, t);
    let rows = [
        ("welcome.computer", "", start::machine(w)),
        ("pc.cpu", "cpu", processor(sp, t)),
        ("pc.graphics", "graphics", graphics(sp)),
        ("pc.memory", "memory", None),
        ("hw.row.disk", "storage", first),
        ("hw.row.disk2", "", second),
        ("pc.network", "wired_network", network(sp, t)),
        ("pc.secure_boot", "secure_boot", None),
    ];
    let mut out = Vec::new();
    for (label, id, says) in rows {
        let at = checks.iter().position(|c| c.id == id);
        let check = at.map(|n| checks.remove(n));
        let says = says.or_else(|| check.as_ref().map(|c| c.value.clone()));
        out.extend(says.map(|says| row(t.t(label), says, check.as_ref(), t)));
    }
    for c in checks.iter().filter(|c| start::wrong(c)) {
        let label = t.t_or(&format!("hw.item.{}", c.id), &c.item);
        out.push(row(label, c.value.clone(), Some(c), t));
    }
    out.retain(|r| !r.says.is_empty());
    out
}

fn row(label: String, says: String, check: Option<&Check>, t: &Texts) -> Row {
    let bad = check.filter(|c| start::wrong(c));
    let advice = bad.map(|c| t.t_or(&format!("hw.note.{}", c.id), &c.advice));
    Row {
        label,
        says: [Some(says), advice]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" \u{b7} "),
        wrong: bad.is_some(),
    }
}

fn processor(sp: &Value, t: &Texts) -> Option<String> {
    let model = sp["cpu"]["model"].as_str().filter(|m| !m.is_empty())?;
    Some(match sp["cpu"]["threads"].as_u64() {
        Some(n) if n > 0 => format!(
            "{model} \u{b7} {}",
            t.fill("pc.threads", &[("n", &n.to_string())])
        ),
        _ => model.to_string(),
    })
}

/// Who made the graphics cards, each once.
fn graphics(sp: &Value) -> Option<String> {
    let mut makers: Vec<&str> = Vec::new();
    for g in sp["graphics"].as_array()? {
        let maker = g["vendor"].as_str().unwrap_or_default();
        if !maker.is_empty() && !makers.contains(&maker) {
            makers.push(maker);
        }
    }
    (!makers.is_empty()).then(|| makers.join(", "))
}

/// The first disk inside, and the others.
fn disks(sp: &Value, t: &Texts) -> (Option<String>, Option<String>) {
    let Some(all) = sp["disks"].as_array() else {
        return (None, None);
    };
    let mut inside = all.iter().filter(|d| d["internal"] == true).map(|d| {
        let size = d["size_bytes"].as_u64().filter(|b| *b > 0).map(gb);
        [size.as_deref(), d["model"].as_str()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
    });
    let first = inside.next().unwrap_or_else(|| t.t("hw.row.none"));
    let more = inside.collect::<Vec<_>>().join(", ");
    (Some(first), (!more.is_empty()).then_some(more))
}

/// What this computer can connect with. One that does not work is the
/// check's to tell.
fn network(sp: &Value, t: &Texts) -> Option<String> {
    let all = sp["network"].as_array()?;
    let has = |kind: &str| {
        all.iter()
            .any(|n| n["kind"] == kind && n["working"] == true)
    };
    match (has("wired"), has("wifi")) {
        (true, true) => Some(t.t("hw.row.both")),
        (true, false) => Some(t.t("hw.row.ethernet")),
        (false, true) => Some(t.t("pc.net.wifi")),
        (false, false) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn t() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    fn laptop() -> Value {
        let c = |id: &str, item: &str, status: &str, value: &str| json!({"id": id, "item": item, "status": status, "value": value, "advice": "Do this."});
        json!({"hardware": {
        "machine": "Lenovo ThinkPad",
        "checks": [
            c("cpu", "Processor", "ok", "Intel Core i5 (8 threads)"),
            c("memory", "Memory", "ok", "16 GB"),
            c("uefi", "Startup (UEFI)", "ok", "UEFI"),
            c("secure_boot", "Secure Boot", "ok", "Off"),
            c("tpm", "Security chip (TPM)", "note", "Not found"),
            c("storage", "Storage", "ok", "1 internal disk"),
            c("graphics", "Graphics", "ok", "Intel"),
        ],
        "specs": {
            "cpu": {"model": "Intel Core i5", "threads": 8},
            "disks": [
                {"model": "Samsung 980", "size_bytes": 512_110_190_592u64, "internal": true},
                {"model": "SanDisk Cruzer", "size_bytes": 32_010_928_128u64, "internal": false},
                {"model": "WD Blue", "size_bytes": 2_000_000_000_000u64, "internal": true},
            ],
            "graphics": [{"vendor": "Intel"}, {"vendor": "Intel"}],
            "network": [{"kind": "wifi", "working": true}, {"kind": "wired", "working": true}],
        }}})
    }

    fn said(w: &Value) -> Vec<(String, String)> {
        rows(w, &t())
            .into_iter()
            .map(|r| (r.label, r.says))
            .collect()
    }

    #[test]
    fn the_rows_stand_as_in_the_demo() {
        let want = [
            ("Computer", "Lenovo ThinkPad"),
            ("Processor", "Intel Core i5 · 8 threads"),
            ("Graphics", "Intel"),
            ("Memory", "16 GB"),
            ("System disk", "512 GB Samsung 980"),
            ("Second internal disk", "2 TB WD Blue"),
            ("Network", "Ethernet and Wi-Fi"),
            ("Secure Boot", "Off"),
        ];
        let want: Vec<_> = want
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        assert_eq!(said(&laptop()), want);
        assert!(rows(&laptop(), &t()).iter().all(|r| !r.wrong));
    }

    #[test]
    fn what_is_wrong_is_always_told() {
        let mut w = laptop();
        w["hardware"]["checks"][1]["status"] = json!("fail");
        w["hardware"]["checks"][2]["status"] = json!("fail");
        let rows = rows(&w, &t());
        let bad: Vec<&Row> = rows.iter().filter(|r| r.wrong).collect();
        assert_eq!(bad.len(), 2);
        assert!(bad[0].says.starts_with("16 GB \u{b7} "));
        assert_eq!(bad[1].label, "Start-up mode");
    }

    #[test]
    fn a_computer_without_a_disk_says_so() {
        let mut w = laptop();
        w["hardware"]["specs"]["disks"] = json!([]);
        assert!(said(&w).contains(&("System disk".into(), "None".into())));
        // Before the check is done there is nothing to list.
        assert!(said(&json!({"hardware": {"pending": true, "checks": []}})).is_empty());
    }
}
