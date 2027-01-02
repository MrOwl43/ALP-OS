// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > About (0.2.7 parity): what the screen says about the
//! computer's parts and about updates, as plain lists the page draws.

use crate::i18n::Texts;
use serde_json::Value;

/// One line of the hardware list: a label and one or more values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub label: String,
    pub values: Vec<String>,
}

pub(crate) fn gb(b: u64) -> String {
    if b >= 1_000_000_000_000 {
        let tb = format!("{:.1}", b as f64 / 1e12);
        format!("{} TB", tb.strip_suffix(".0").unwrap_or(&tb))
    } else {
        format!("{} GB", (b as f64 / 1e9).round() as u64)
    }
}

fn mem(b: u64) -> String {
    let g = format!("{:.1}", b as f64 / 1_073_741_824.0);
    format!("{} GB", g.strip_suffix(".0").unwrap_or(&g))
}

fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

fn join(parts: Vec<Option<String>>) -> String {
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// The computer's parts and the addresses on the home network, as the web
/// console listed them. An alpd without `hardware.specs` gives the
/// start-up check instead.
pub fn specs(w: &Value, t: &Texts) -> Vec<Spec> {
    let mut rows: Vec<Spec> = Vec::new();
    let mut add = |label: String, values: Vec<String>| {
        let values: Vec<String> = values.into_iter().filter(|v| !v.is_empty()).collect();
        if !values.is_empty() {
            rows.push(Spec { label, values });
        }
    };
    let hw = &w["hardware"];
    let yn = |v: &Value, yes: &str, no: &str| match v.as_bool() {
        Some(true) => t.t(yes),
        Some(false) => t.t(no),
        None => t.t("pc.unknown"),
    };
    add(
        t.t("pc.machine"),
        text(&hw["machine"]).into_iter().collect(),
    );
    let sp = &hw["specs"];
    if sp.is_object() {
        let cpu = &sp["cpu"];
        add(
            t.t("pc.cpu"),
            vec![join(vec![
                text(&cpu["model"]),
                cpu["threads"]
                    .as_u64()
                    .filter(|n| *n > 0)
                    .map(|n| t.fill("pc.threads", &[("n", &n.to_string())])),
            ])],
        );
        add(
            t.t("pc.memory"),
            sp["memory_bytes"]
                .as_u64()
                .filter(|b| *b > 0)
                .map(mem)
                .into_iter()
                .collect(),
        );
        add(
            t.t("pc.disks"),
            sp["disks"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|d| {
                            let kind = d["kind"].as_str().unwrap_or_default();
                            let kind_key = format!("pc.disk.{kind}");
                            let kind_text = if kind.is_empty() {
                                None
                            } else if t.t(&kind_key) == kind_key {
                                Some(kind.to_string())
                            } else {
                                Some(t.t(&kind_key))
                            };
                            join(vec![
                                text(&d["model"]).or_else(|| text(&d["name"])),
                                d["size_bytes"].as_u64().filter(|b| *b > 0).map(gb),
                                kind_text,
                                Some(if d["system"].as_bool() == Some(true) {
                                    t.t("pc.disk.system")
                                } else {
                                    // Not told: nothing is said about it.
                                    match d["internal"].as_bool() {
                                        Some(true) => t.t("pc.disk.internal"),
                                        Some(false) => t.t("pc.disk.external"),
                                        None => String::new(),
                                    }
                                })
                                .filter(|s| !s.is_empty()),
                            ])
                        })
                        .collect()
                })
                .unwrap_or_default(),
        );
        add(
            t.t("pc.graphics"),
            sp["graphics"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|g| join(vec![text(&g["vendor"]), text(&g["pci_id"])]))
                        .collect()
                })
                .unwrap_or_default(),
        );
        add(
            t.t("pc.network"),
            sp["network"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|n| {
                            join(vec![
                                text(&n["name"]),
                                match n["kind"].as_str() {
                                    Some("wifi") => Some(t.t("pc.net.wifi")),
                                    Some("wired") => Some(t.t("pc.net.wired")),
                                    _ => None,
                                },
                                text(&n["driver"]),
                                (n["usb"].as_bool() == Some(true)).then(|| "USB".to_string()),
                                (n["working"].as_bool() == Some(false))
                                    .then(|| t.t("pc.net.notworking")),
                            ])
                        })
                        .collect()
                })
                .unwrap_or_default(),
        );
        add(
            t.t("pc.tpm"),
            vec![match text(&sp["tpm"]) {
                Some(v) => t.fill("pc.tpm.v", &[("v", &v)]),
                None => t.t("pc.tpm.none"),
            }],
        );
        add(
            t.t("pc.uefi"),
            vec![yn(&sp["uefi"], "pc.uefi.yes", "pc.uefi.no")],
        );
        add(
            t.t("pc.secure_boot"),
            vec![yn(&sp["secure_boot"], "pc.on", "pc.off")],
        );
        let bat = &sp["battery"];
        add(
            t.t("pc.battery"),
            vec![if bat.is_object() {
                join(vec![
                    text(&bat["model"]),
                    bat["health_percent"]
                        .as_u64()
                        .map(|n| t.fill("pc.battery.health", &[("n", &n.to_string())])),
                ])
            } else {
                t.t("pc.battery.none")
            }],
        );
    } else if let Some(checks) = hw["checks"].as_array() {
        for c in checks {
            let label = text(&c["item"]).unwrap_or_default();
            let value = text(&c["value"])
                .or_else(|| c["status"].as_str().map(|s| t.t(&format!("hw.{s}"))))
                .unwrap_or_default();
            add(label, vec![value]);
        }
    }
    if let Some(p) = battery_now(w, t) {
        add(t.t("pc.battery.now"), vec![p]);
    }
    add(
        t.t("pc.addresses"),
        w["network"]["addresses"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| {
                        let ip = text(&x["address"]).or_else(|| text(&x["ip"]))?;
                        Some(match x["kind"].as_str() {
                            Some("wifi") => format!("{ip} · {}", t.t("pc.net.wifi")),
                            Some("wired") => format!("{ip} · {}", t.t("pc.net.wired")),
                            _ => ip,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
    );
    rows
}

/// "Battery 80%, plugged in" (only when the computer has a battery).
pub fn battery_now(w: &Value, t: &Texts) -> Option<String> {
    let b = &w["system"]["battery"];
    let n = b["percent"].as_u64()?;
    let key = if b["charging"].as_bool() == Some(true) {
        "tray.battery.charging"
    } else {
        "tray.battery"
    };
    Some(t.fill(key, &[("n", &n.to_string())]))
}

/// "76% · Charging, plugged in" (Settings > Power, demo 0.28).
pub fn battery_line(w: &Value, t: &Texts) -> Option<String> {
    let b = &w["system"]["battery"];
    let n = b["percent"].as_u64()?;
    let how = match (b["charging"].as_bool() == Some(true), n) {
        (true, _) => "battery.charging",
        (false, 0..=20) => "battery.soon",
        (false, _) => "battery.on",
    };
    Some(format!("{n}% · {}", t.t(how)))
}

/// What the update row can do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateAction {
    Check,
    Install,
    Restart,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateView {
    pub text: String,
    /// The one button the row offers, with its words.
    pub action: Option<(UpdateAction, String)>,
    /// A job is running: the row shows a wait line and no button.
    pub busy: bool,
}

/// The update row, from `state.update` (0.2.7 words, ADR 0026).
pub fn update_view(w: &Value, t: &Texts) -> Option<UpdateView> {
    let u = &w["update"];
    if !u.is_object() {
        return None;
    }
    let check = || Some((UpdateAction::Check, t.t("upd.check")));
    if u["supported"].as_bool() != Some(true) {
        // Only a stick is updated by writing it again.
        let key = match w["hardware"]["on_stick"].as_bool() {
            Some(true) => "upd.unsupported",
            Some(false) => "upd.unsupported.installed",
            None => "upd.unsupported.unknown",
        };
        return Some(UpdateView {
            text: t.t(key),
            action: None,
            busy: false,
        });
    }
    let job = &u["job"];
    if job["state"].as_str() == Some("running") {
        let text = match job["percent"].as_u64() {
            Some(n) => t.fill("upd.progress", &[("n", &n.to_string())]),
            None => text(&job["message"]).unwrap_or_else(|| t.t("upd.starting")),
        };
        return Some(UpdateView {
            text,
            action: None,
            busy: true,
        });
    }
    if let Some(m) = text(&u["error"]["message"]) {
        return Some(UpdateView {
            text: m,
            action: check(),
            busy: false,
        });
    }
    let n = &u["newer"];
    let v = text(&n["version"]).unwrap_or_default();
    Some(match n["state"].as_str() {
        Some("available") => UpdateView {
            text: t.fill("upd.ready", &[("v", &v)]),
            action: Some((UpdateAction::Install, t.fill("upd.install", &[("v", &v)]))),
            busy: false,
        },
        Some("installed") => UpdateView {
            text: t.fill("upd.installed", &[("v", &v)]),
            action: Some((UpdateAction::Restart, t.t("power.restart.yes"))),
            busy: false,
        },
        Some("failed") => UpdateView {
            text: t.fill("upd.failed", &[("v", &v)]),
            action: check(),
            busy: false,
        },
        // Plain words with the version (UX review 0.2.86, P1 daily 3):
        // "You have the latest version (0.2.86)."
        _ => UpdateView {
            text: {
                let now = text(&u["current"]).unwrap_or_default();
                // A state this screen does not know is not "the latest".
                let none = u["checked"].as_bool() == Some(true) && n["state"].is_null();
                let key = match (none, now.is_empty()) {
                    (true, false) => "upd.latest",
                    (true, true) => "upd.none",
                    (false, false) => "upd.ask.short",
                    (false, true) => "upd.ask",
                };
                t.fill(key, &[("v", &now)])
            },
            action: check(),
            busy: false,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn t() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    #[test]
    fn hardware_lines_read_like_the_web_page() {
        let w = json!({
            "hardware": {"machine": "ASUS X422U", "specs": {
                "cpu": {"model": "Intel Core i5", "threads": 4},
                "memory_bytes": 8589934592u64,
                "disks": [{"model": "Samsung SSD", "size_bytes": 500107862016u64, "kind": "sata", "internal": true}],
                "tpm": "2.0", "uefi": true, "secure_boot": false,
                "battery": {"health_percent": 91}}},
            "system": {"battery": {"percent": 80, "charging": true}},
            "network": {"addresses": [{"address": "192.168.1.20", "kind": "wired"}]}
        });
        let s = specs(&w, &t());
        let get = |l: &str| s.iter().find(|r| r.label == l).map(|r| r.values.clone());
        assert_eq!(get("Model"), Some(vec!["ASUS X422U".into()]));
        assert_eq!(
            get("Processor"),
            Some(vec!["Intel Core i5 · 4 threads".into()])
        );
        assert_eq!(get("Memory"), Some(vec!["8 GB".into()]));
        assert_eq!(
            get("Disks"),
            Some(vec!["Samsung SSD · 500 GB · SATA · Built in".into()])
        );
        assert_eq!(get("Security chip"), Some(vec!["TPM 2.0".into()]));
        assert_eq!(get("Secure Boot"), Some(vec!["Off".into()]));
        assert_eq!(
            get("Battery"),
            Some(vec!["91% of its original capacity".into()])
        );
        assert_eq!(
            get("Battery now"),
            Some(vec!["Battery 80%, plugged in".into()])
        );
        assert_eq!(
            get("Addresses on your home network"),
            Some(vec!["192.168.1.20 · Cable".into()])
        );
    }

    #[test]
    fn an_older_alpd_gives_the_start_up_check() {
        let w = json!({"hardware": {"checks": [
            {"item": "Memory", "value": "8 GB", "status": "ok"},
            {"item": "Processor", "value": "", "status": "ok"}]}});
        let s = specs(&w, &t());
        assert_eq!(s[0].label, "Memory");
        assert_eq!(s[0].values, vec!["8 GB".to_string()]);
        assert!(!s[1].values[0].is_empty());
    }

    #[test]
    fn the_update_row_follows_alpd() {
        let t = t();
        let mut w = json!({"update": {"supported": false}});
        let v = update_view(&w, &t).unwrap();
        assert_eq!(v.text, t.t("upd.unsupported.unknown"));
        assert!(v.action.is_none());
        w["hardware"]["on_stick"] = json!(false);
        assert_eq!(
            update_view(&w, &t).unwrap().text,
            t.t("upd.unsupported.installed")
        );
        w["hardware"]["on_stick"] = json!(true);
        assert_eq!(update_view(&w, &t).unwrap().text, t.t("upd.unsupported"));
        w = json!({"update": {"supported": true, "checked": false}});
        let v = update_view(&w, &t).unwrap();
        assert_eq!(v.action.as_ref().unwrap().0, UpdateAction::Check);
        assert_eq!(v.text, t.t("upd.ask"));
        w["update"]["checked"] = json!(true);
        assert_eq!(update_view(&w, &t).unwrap().text, t.t("upd.none"));
        // With the version alpd runs: plain words with the number.
        w["update"]["current"] = json!("0.2.86");
        assert_eq!(
            update_view(&w, &t).unwrap().text,
            "You have the latest version (0.2.86)."
        );
        w["update"]["checked"] = json!(false);
        assert!(
            update_view(&w, &t)
                .unwrap()
                .text
                .starts_with("You have version 0.2.86.")
        );
        w["update"]["checked"] = json!(true);
        w["update"]["newer"] = json!({"state": "available", "version": "0.2.90"});
        let v = update_view(&w, &t).unwrap();
        assert_eq!(v.action.as_ref().unwrap().0, UpdateAction::Install);
        assert!(v.text.starts_with("Version 0.2.90 is ready"));
        w["update"]["job"] = json!({"state": "running", "percent": 40});
        let v = update_view(&w, &t).unwrap();
        assert!(v.busy && v.action.is_none() && v.text.contains("40%"));
        w["update"]["job"] = Value::Null;
        w["update"]["newer"]["state"] = json!("installed");
        let v = update_view(&w, &t).unwrap();
        assert_eq!(v.action.as_ref().unwrap().0, UpdateAction::Restart);
        w["update"]["error"] = json!({"message": "No answer from the update server."});
        assert_eq!(
            update_view(&w, &t).unwrap().text,
            "No answer from the update server."
        );
    }
}
