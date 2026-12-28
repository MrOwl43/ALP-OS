// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Network, address settings (ADR 0045): what the GTK page
//! shows and sends, without GTK. alpd checks every value; the screen only
//! fills the form and passes the typed text on.

use serde_json::{Value, json};

/// alpd offers the address settings (feature `network_settings`).
pub fn offered(w: &Value) -> bool {
    w["features"]
        .as_array()
        .is_some_and(|f| f.iter().any(|x| x == "network_settings"))
}

/// The kept mode is a fixed address.
pub fn manual(w: &Value) -> bool {
    w["network"]["ipv4_mode"] == "manual"
}

/// Seconds left for a change waiting for "Keep".
pub fn pending(w: &Value) -> Option<u64> {
    w["network"]["settings_pending"].as_u64()
}

/// Which change waits (its number goes with "Keep" and "Undo").
pub fn pending_change(w: &Value) -> Option<u64> {
    w["network"]["settings_change"].as_u64()
}

/// A change asks for the ALP-OS Password only where one exists (not at
/// first start, not without protection), as alpd does.
pub fn needs_password(w: &Value) -> bool {
    w["lock"]["state"] != "setup" && w["lock"]["protection"] != "none"
}

/// What the form starts with.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Form {
    pub manual: bool,
    pub address: String,
    pub prefix: String,
    pub gateway: String,
    /// The DNS servers, separated by commas.
    pub dns: String,
}

fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// From `GET network/settings`: the kept fixed address, else what the port
/// has now (from the router), so switching to manual starts from working
/// numbers. With no DNS server kept, manual starts with the router.
pub fn form(v: &Value) -> Form {
    let kept = &v["settings"];
    let manual = kept["mode"] == "manual";
    let from = if manual { kept } else { &v["current"] };
    let dns: Vec<String> = kept["dns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| d.as_str().map(str::to_string))
        .collect();
    let gateway = s(&from["gateway"]);
    Form {
        manual,
        address: s(&from["address"]),
        prefix: match s(&from["prefix"]) {
            p if p.is_empty() => "24".into(),
            p => p,
        },
        dns: if dns.is_empty() && manual {
            gateway.clone()
        } else {
            dns.join(", ")
        },
        gateway,
    }
}

/// The DNS servers typed, split at commas and spaces.
pub fn dns_list(text: &str) -> Vec<String> {
    text.split([',', ' ', ';'])
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

/// The body of `POST network/settings` (the password is added apart).
pub fn request(f: &Form) -> Value {
    if f.manual {
        json!({"mode": "manual", "address": f.address.trim(), "prefix": f.prefix.trim(),
               "gateway": f.gateway.trim(), "dns": dns_list(&f.dns)})
    } else {
        json!({"mode": "dhcp", "dns": dns_list(&f.dns)})
    }
}

/// The form field an alpd error belongs to (to put the cursor there).
pub fn field_of(key: &str) -> Option<&'static str> {
    Some(match key {
        "network.address" => "address",
        "network.prefix" => "prefix",
        "network.gateway" => "gateway",
        "network.dns" => "dns",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_reading() {
        let w = json!({"features": ["prefs", "network_settings"],
                       "network": {"ipv4_mode": "manual", "settings_pending": 42},
                       "lock": {"state": "open", "protection": "password"}});
        assert!(offered(&w) && manual(&w) && needs_password(&w));
        assert_eq!(pending(&w), Some(42));
        let old = json!({"features": ["prefs"], "network": {},
                         "lock": {"state": "setup", "protection": "none"}});
        assert!(!offered(&old) && !manual(&old) && !needs_password(&old));
        assert_eq!(pending(&old), None);
        assert!(!needs_password(
            &json!({"lock": {"state": "open", "protection": "none"}})
        ));
    }

    #[test]
    fn form_from_dhcp_uses_the_address_now() {
        let v = json!({"settings": {"mode": "dhcp", "dns": []},
                       "current": {"address": "192.168.1.8", "prefix": 24, "gateway": "192.168.1.1"}});
        assert_eq!(
            form(&v),
            Form {
                manual: false,
                address: "192.168.1.8".into(),
                prefix: "24".into(),
                gateway: "192.168.1.1".into(),
                dns: String::new(),
            }
        );
        let none = json!({"settings": {"mode": "dhcp", "dns": ["1.1.1.1", "9.9.9.9"]},
                          "current": {"address": null, "prefix": null, "gateway": null}});
        let f = form(&none);
        assert_eq!((f.address.as_str(), f.prefix.as_str()), ("", "24"));
        assert_eq!(f.dns, "1.1.1.1, 9.9.9.9");
    }

    #[test]
    fn form_from_a_kept_fixed_address() {
        let v = json!({"settings": {"mode": "manual", "address": "10.0.0.5", "prefix": 8,
                                    "gateway": "10.0.0.1", "dns": []},
                       "current": {"address": "10.9.9.9", "prefix": 16, "gateway": "10.9.0.1"}});
        let f = form(&v);
        assert!(f.manual);
        assert_eq!((f.address.as_str(), f.prefix.as_str()), ("10.0.0.5", "8"));
        assert_eq!(f.dns, "10.0.0.1");
    }

    #[test]
    fn requests() {
        let f = Form {
            manual: true,
            address: " 192.168.1.50 ".into(),
            prefix: "255.255.255.0".into(),
            gateway: "192.168.1.1".into(),
            dns: "1.1.1.1, 9.9.9.9;  2606:4700:4700::1111".into(),
        };
        assert_eq!(
            request(&f),
            json!({"mode": "manual", "address": "192.168.1.50", "prefix": "255.255.255.0",
                   "gateway": "192.168.1.1", "dns": ["1.1.1.1", "9.9.9.9", "2606:4700:4700::1111"]})
        );
        let auto = Form {
            manual: false,
            dns: String::new(),
            ..f
        };
        assert_eq!(request(&auto), json!({"mode": "dhcp", "dns": []}));
        assert_eq!(field_of("network.gateway"), Some("gateway"));
        assert_eq!(field_of("password.wrong"), None);
    }
}
