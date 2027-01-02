// SPDX-License-Identifier: AGPL-3.0-or-later
//! The page before the full file manager (ADR 0085): every disk of this
//! computer, and which ones may be changed. Pure model, no GTK.

use serde_json::Value;

use crate::finder_view::size;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    /// The disk's own name; empty: it has none.
    pub name: String,
    pub icon: &'static str,
    /// Keys of what the line says, in order.
    pub keys: Vec<String>,
    /// How large it is, in words.
    pub size: String,
    /// It opens at all.
    pub opens: bool,
    /// It may be changed after the password and the slide.
    pub may_change: bool,
}

/// Every word alpd may give for "cannot be shown" and "stays read-only".
pub const WHY: [&str; 4] = ["archive", "locked", "empty", "kind"];
pub const KEEP: [&str; 3] = ["archive", "kind", "switch"];

fn known(list: &[&'static str], w: &str) -> &'static str {
    list.iter().find(|k| **k == w).copied().unwrap_or("kind")
}

pub fn rows(v: &Value) -> Vec<Row> {
    let list = v["places"].as_array().map_or(&[][..], Vec::as_slice);
    list.iter()
        .filter_map(|p| {
            let kind = p["kind"].as_str()?;
            let refused = p["refused"].as_str();
            let keep = p["look_only"].as_str();
            let mut keys = vec![format!(
                "fileman.kind.{}",
                match kind {
                    "report" | "archive" | "external" => kind,
                    _ => "internal",
                }
            )];
            if let Some(w) = refused {
                keys.push(format!("fileman.why.{}", known(&WHY, w)));
            } else if let Some(w) = keep {
                keys.push(format!("fileman.keep.{}", known(&KEEP, w)));
            } else {
                keys.push("fileman.look".into());
            }
            let bytes = p["size_bytes"].as_u64().unwrap_or(0);
            Some(Row {
                id: p["id"].as_str()?.to_string(),
                name: p["name"].as_str().unwrap_or_default().to_string(),
                icon: match kind {
                    "report" => "alp:list",
                    "archive" => "alp:folder",
                    "external" if p["stick"] == true => "alp:usb",
                    "external" if p["ssd"] == true => "alp:extssd",
                    "external" => "alp:exthdd",
                    _ if p["ssd"] == true => "alp:ssd",
                    _ => "alp:hdd",
                },
                keys,
                size: if bytes > 0 {
                    size(bytes)
                } else {
                    String::new()
                },
                opens: refused.is_none(),
                may_change: refused.is_none() && keep.is_none(),
            })
        })
        .collect()
}

/// Open, or its disks are still being let go.
pub fn running(w: &Value) -> bool {
    matches!(
        w["file_manager"]["state"].as_str(),
        Some("running" | "closing")
    )
}

/// Its window is closed, and ALP-OS still lets go of the disks.
pub fn closing(w: &Value) -> bool {
    w["file_manager"]["state"].as_str() == Some("closing")
}

/// A disk does not answer any more while it closes: what to tell.
pub fn stuck(w: &Value) -> Option<&'static str> {
    match w["file_manager"]["stuck"].as_str().filter(|_| closing(w))? {
        "unplug" => Some("fileman.stuck.unplug"),
        _ => Some("fileman.stuck.restart"),
    }
}

/// The words for `n` disks: a key of its own for more than one.
pub fn many(key: &str, n: usize) -> String {
    if n > 1 {
        format!("{key}.many")
    } else {
        key.to_string()
    }
}

/// How the last one ended: kind of note and words, if there is something
/// to say.
pub fn ended(w: &Value) -> Option<(&'static str, &'static str)> {
    ended_as(w["file_manager"]["ended"].as_str()?)
}

/// [`ended`] for alpd's word alone (its event `file_manager` has it too).
pub fn ended_as(how: &str) -> Option<(&'static str, &'static str)> {
    match how {
        "written" => Some(("ok", "fileman.ended.written")),
        "saved" => Some(("ok", "fileman.ended.saved")),
        "pulled" => Some(("bad", "fileman.ended.pulled")),
        "unwritten" => Some(("bad", "fileman.ended.unwritten")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_line_for_every_disk_and_a_switch_only_where_it_may_change() {
        let ssd = json!({"places": [{"id": "s", "kind": "external", "ssd": true}]});
        assert_eq!(rows(&ssd)[0].icon, "alp:extssd");
        let more = json!({"places": [{"id": "u", "kind": "external", "stick": true},
            {"id": "i", "kind": "internal", "ssd": true}, {"id": "h", "kind": "internal"}]});
        let icons: Vec<_> = rows(&more).iter().map(|r| r.icon).collect();
        assert_eq!(icons, ["alp:usb", "alp:ssd", "alp:hdd"]);
        let v = json!({"places": [
            {"id": "report", "name": "ALP-REPORT", "kind": "report", "size_bytes": 512_000_000u64, "refused": null, "look_only": null},
            {"id": "archive", "name": "ALP-Archive", "kind": "archive", "size_bytes": 0, "refused": null, "look_only": "archive"},
            {"id": "a", "name": "", "kind": "internal", "size_bytes": 5, "refused": "locked", "look_only": null},
            {"id": "b", "name": "USB", "kind": "external", "size_bytes": 5, "refused": null, "look_only": "something new"},
        ]});
        let r = rows(&v);
        assert_eq!(r.len(), 4);
        assert!(r[0].opens && r[0].may_change && !r[0].size.is_empty());
        assert!(r[1].opens && !r[1].may_change && r[1].size.is_empty());
        assert!(!r[2].opens && !r[2].may_change);
        assert_eq!(r[2].keys[1], "fileman.why.locked");
        assert_eq!(r[3].keys[1], "fileman.keep.kind");
        assert!(rows(&Value::Null).is_empty());
    }

    #[test]
    fn how_it_ended() {
        let w = |e: Value| json!({"file_manager": {"state": "off", "ended": e}});
        assert_eq!(
            ended(&w(json!("pulled"))),
            Some(("bad", "fileman.ended.pulled"))
        );
        assert_eq!(
            ended(&w(json!("written"))),
            Some(("ok", "fileman.ended.written"))
        );
        assert_eq!(
            ended(&w(json!("saved"))),
            Some(("ok", "fileman.ended.saved"))
        );
        let c = json!({"file_manager": {"state": "closing"}});
        assert!(running(&c) && closing(&c) && !closing(&w(Value::Null)));
        assert_eq!(stuck(&c), None);
        let c = json!({"file_manager": {"state": "closing", "stuck": "unplug"}});
        assert_eq!(stuck(&c), Some("fileman.stuck.unplug"));
        let c = json!({"file_manager": {"state": "off", "stuck": "restart"}});
        assert_eq!(stuck(&c), None);
        assert_eq!(ended(&w(Value::Null)), None);
        assert!(!running(&w(Value::Null)));
        assert!(running(&json!({"file_manager": {"state": "running"}})));
    }

    #[test]
    fn every_word_is_there() {
        let en: Value =
            serde_json::from_str(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        let mut keys: Vec<String> = Vec::new();
        keys.extend(WHY.iter().map(|w| format!("fileman.why.{w}")));
        keys.extend(KEEP.iter().map(|w| format!("fileman.keep.{w}")));
        keys.extend(
            ["report", "archive", "internal", "external"].map(|k| format!("fileman.kind.{k}")),
        );
        keys.extend(
            [
                "fileman.ended.written",
                "fileman.ended.saved",
                "fileman.ended.pulled",
                "fileman.ended.unwritten",
                "fileman.stuck.unplug",
                "fileman.stuck.restart",
                "fileman.closing",
                "fileman.warn.title",
                "fileman.warn.lead",
                "fileman.warn.keep2",
            ]
            .iter()
            .flat_map(|k| [many(k, 1), many(k, 2)]),
        );
        keys.extend(["fileman.look", "fileman.ending"].map(Into::into));
        keys.extend(
            [
                "running",
                "busy",
                "no_password",
                "gone",
                "change",
                "windows",
                "failed",
            ]
            .map(|k| format!("err.fileman.{k}")),
        );
        for k in keys {
            assert!(en[&k].is_string(), "{k}");
        }
    }
}
