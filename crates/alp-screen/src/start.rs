// SPDX-License-Identifier: AGPL-3.0-or-later
//! The first setup pages before the install choice (0.2.6 order, owner
//! 2026-11-26): Welcome (the hardware check, date, time and time zone) and
//! Network (cable or Wi-Fi). Facts from alpd's state, for the GTK pages.

use serde_json::Value;

/// One line of the hardware check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub id: String,
    pub item: String,
    /// `ok`, `note`, `warn` or `bad`.
    pub status: String,
    pub value: String,
    pub advice: String,
}

/// The hardware check lines (the network line is shown on its own) and
/// whether the check is still running.
pub fn checks(w: &Value) -> (Vec<Check>, bool) {
    let hw = &w["hardware"];
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let list = hw["checks"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|c| !matches!(c["id"].as_str(), Some("network" | "wired_network")))
                .map(|c| Check {
                    id: s(&c["id"]),
                    item: s(&c["item"]),
                    // alpd's `fail` (alp-hw) is the pages' `bad`.
                    status: match c["status"].as_str() {
                        Some("fail") => "bad".into(),
                        _ => s(&c["status"]),
                    },
                    value: s(&c["value"]),
                    advice: s(&c["advice"]),
                })
                .collect()
        })
        .unwrap_or_default();
    (list, hw["pending"].as_bool().unwrap_or(false))
}

/// The computer's make and model, where its maker wrote them.
pub fn machine(w: &Value) -> Option<String> {
    let m = w["hardware"]["machine"].as_str()?.trim();
    (!m.is_empty()).then(|| m.to_string())
}

/// The line under "Computer" on Welcome (demo 0.28): its model, memory and
/// rating, as far as they are known; "Details" before that.
pub fn computer_line(w: &Value, t: &crate::i18n::Texts) -> String {
    let hw = &w["hardware"];
    let mut parts: Vec<String> = machine(w).into_iter().collect();
    if let Some(b) = hw["specs"]["memory_bytes"].as_u64().filter(|b| *b > 0) {
        // What was sold as 16 GB reports a little less.
        let gb = (b as f64 / 1_073_741_824.0).ceil() as u64;
        parts.push(t.fill("welcome.memory", &[("n", &gb.to_string())]));
    }
    if let Some(r) = rating(w) {
        parts.push(t.fill("welcome.rating", &[("n", &r.score.to_string())]));
    }
    if parts.is_empty() {
        t.t("welcome.details")
    } else {
        parts.join(" · ")
    }
}

/// A check that gets a row of its own on Welcome (UX review 0.2.86, P1
/// setup 4): a failure, or a warning a person can act on. No security
/// chip or Secure Boot off is normal for many home computers: it stays in
/// the details.
pub fn wrong(c: &Check) -> bool {
    c.status == "bad"
        || (c.status == "warn" && !matches!(c.id.as_str(), "tpm" | "security_chip" | "secure_boot"))
}

/// The hardware rating (ADR 0050, demo 0.28 Welcome > Details): the score
/// 1 to 10 and the text keys of its chip and of the photo search level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rating {
    pub score: u8,
    pub label: String,
    pub search: String,
    /// Below 2: "we recommend not installing" (the person may go on).
    pub not_recommended: bool,
}

/// `hardware.rating`; `None` from an alpd without it or a check that
/// failed. Only keys alpd may send are taken.
pub fn rating(w: &Value) -> Option<Rating> {
    let r = &w["hardware"]["rating"];
    let score = u8::try_from(r["score"].as_u64()?)
        .ok()
        .filter(|s| (1..=10).contains(s))?;
    let key = |v: &Value, ok: &[&str]| v.as_str().filter(|k| ok.contains(k)).map(str::to_string);
    Some(Rating {
        score,
        label: key(
            &r["label"],
            &[
                "rating.not_recommended",
                "rating.good",
                "rating.excellent",
                "rating.perfect",
            ],
        )?,
        search: key(
            &r["search"],
            &[
                "rating.search.none",
                "rating.search.small",
                "rating.search.medium",
            ],
        )?,
        not_recommended: r["not_recommended"].as_bool().unwrap_or(score < 2),
    })
}

/// Under 4 GB of memory: setup does not go on.
pub fn too_small(checks: &[Check]) -> bool {
    checks.iter().any(|c| c.id == "memory" && c.status == "bad")
}

/// How the computer is on the network now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Net {
    Cable,
    Wifi(String),
    /// A cable is in or Wi-Fi joined, but no address from the router yet.
    Waiting,
    None {
        wifi_present: bool,
    },
}

pub fn net(w: &Value) -> Net {
    let n = &w["network"];
    let ports = n["ports"].as_array().cloned().unwrap_or_default();
    let on = |kind: &str, state: &str| {
        ports
            .iter()
            .find(|p| p["kind"].as_str() == Some(kind) && p["state"].as_str() == Some(state))
    };
    if n["online"].as_bool().unwrap_or(false) {
        if on("wired", "connected").is_some() {
            return Net::Cable;
        }
        if let Some(p) = on("wifi", "connected") {
            return Net::Wifi(p["ssid"].as_str().unwrap_or_default().to_string());
        }
        return Net::Cable;
    }
    if ports.iter().any(|p| p["state"].as_str() == Some("waiting")) {
        return Net::Waiting;
    }
    Net::None {
        wifi_present: n["wifi_present"].as_bool().unwrap_or(false),
    }
}

/// A known Wi-Fi chip whose driver is not installed (`network.drivers`).
pub fn driver_missing(w: &Value) -> bool {
    w["network"]["drivers"]
        .as_array()
        .is_some_and(|a| a.iter().any(|d| d["installed"] == false))
}

/// Setup cannot reach the internet before something is done: no network, or
/// a Wi-Fi chip without its driver.
pub fn needs_net(w: &Value) -> bool {
    match net(w) {
        Net::None { wifi_present } => !wifi_present || driver_missing(w),
        _ => false,
    }
}

/// The Network row of "More options".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetLine {
    pub icon: &'static str,
    pub words: String,
    /// What stands at its end: the words, and whether they say it is ready.
    pub chip: Option<(String, bool)>,
    /// The driver to install, and whether it can be now.
    pub driver: Option<(String, bool)>,
}

/// `refused`: why alpd did not begin to install the driver; `asked`: it has
/// not answered yet.
pub fn net_line(w: &Value, t: &crate::i18n::Texts, refused: Option<&str>, asked: bool) -> NetLine {
    let now = net(w);
    let missing = w["network"]["drivers"]
        .as_array()
        .and_then(|a| a.iter().find(|d| d["installed"] == false));
    let line = |icon, words, chip: Option<(&str, bool)>| NetLine {
        icon,
        words,
        chip: chip.map(|(k, ok)| (t.t(k), ok)),
        driver: None,
    };
    if let Some(d) = missing {
        let job = &w["network"]["drivers_job"];
        let said = job["message"].as_str().unwrap_or_default();
        let running = job["state"] == "running";
        let words = match refused {
            _ if running => said.to_string(),
            Some(why) => why.to_string(),
            None if job["state"] == "failed" => said.to_string(),
            None => t.t("options.net.helper"),
        };
        let online = w["network"]["online"] == true;
        let id = d["pci_id"].as_str().unwrap_or_default().to_string();
        return NetLine {
            driver: Some((id, online && !running && !asked)),
            ..line("alp:wifi", words, Some(("options.net.helper.chip", false)))
        };
    }
    match now {
        Net::Cable => line(
            "alp:cable",
            t.t("options.net.cable"),
            Some(("welcome.net.ready", true)),
        ),
        Net::Wifi(name) => line("alp:wifi", name, Some(("welcome.net.ready", true))),
        Net::Waiting => line("alp:cable", t.t("net.waiting_address"), None),
        Net::None { wifi_present: true } => line("alp:wifi", t.t("options.net.off"), None),
        Net::None { .. } => line(
            "alp:info",
            t.t("options.net.none"),
            Some(("options.net.none.chip", false)),
        ),
    }
}

/// What stands under the time: who set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeFrom {
    Internet,
    /// By a person; `online`: the internet could set it again.
    Hand {
        online: bool,
    },
    /// The computer's own clock.
    Unsure,
}

pub fn time_from(w: &Value) -> TimeFrom {
    let c = &w["clock"];
    if c["synced"] == true {
        TimeFrom::Internet
    } else if c["by_hand"] == true {
        TimeFrom::Hand {
            online: w["network"]["online"] == true,
        }
    } else {
        TimeFrom::Unsure
    }
}

/// A typed time of the day: "9:05", "0905", "21.30".
pub fn typed_time(s: &str) -> Option<(i32, i32)> {
    let s = s.trim();
    let (h, m) = match s.split_once([':', '.']) {
        Some((h, m)) if m.len() == 2 => (h, m),
        None if s.is_ascii() && (3..=4).contains(&s.len()) => s.split_at(s.len() - 2),
        _ => return None,
    };
    let n = |p: &str| -> Option<i32> {
        (!p.is_empty() && p.len() < 3 && p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse().ok())?
    };
    let (h, m) = (n(h)?, n(m)?);
    (h < 24 && m < 60).then_some((h, m))
}

/// Internet from a phone on a cable, for the Wi-Fi driver: where the person
/// is with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneNet {
    /// Which phone?
    Choose,
    /// An iPhone needs a program for its cable that ALP-OS does not have.
    Apple,
    /// What to do on an Android phone; waits until it is online.
    Guide,
    Online {
        /// There is a driver to install.
        driver: bool,
    },
    Installing(String),
    Failed(String),
    Done,
}

/// `apple`: the phone picked.
pub fn phone_net(w: &Value, apple: Option<bool>) -> PhoneNet {
    let n = &w["network"];
    let job = &n["drivers_job"];
    let said = || job["message"].as_str().unwrap_or_default().to_string();
    let driver = driver_missing(w);
    match job["state"].as_str() {
        Some("running") => return PhoneNet::Installing(said()),
        Some("done") if !driver => return PhoneNet::Done,
        Some("failed") if driver && n["online"] == true => return PhoneNet::Failed(said()),
        _ => {}
    }
    match apple {
        _ if n["online"] == true => PhoneNet::Online { driver },
        None => PhoneNet::Choose,
        Some(true) => PhoneNet::Apple,
        Some(false) => PhoneNet::Guide,
    }
}

/// The address phones use to reach this computer (Settings > Network):
/// alpd's server address for phones, else the computer's own address.
pub fn phone_address(w: &Value) -> Option<String> {
    [&w["phone"]["server_url"], &w["network"]["address"]]
        .into_iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

/// The name of the Wi-Fi this computer is connected to, if any (also when
/// a cable is plugged in too).
pub fn wifi_name(w: &Value) -> Option<String> {
    w["network"]["ports"]
        .as_array()?
        .iter()
        .find(|p| p["kind"].as_str() == Some("wifi") && p["state"].as_str() == Some("connected"))
        .and_then(|p| p["ssid"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A Wi-Fi network from `wifi/networks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNet {
    pub ssid: String,
    /// `psk`, `open`, `8021x` or `wep`.
    pub security: String,
    /// 0 to 4.
    pub signal: u8,
    pub connected: bool,
    /// Its password is stored: no need to ask.
    pub known: bool,
}

pub fn networks(v: &Value) -> Vec<WifiNet> {
    let mut list: Vec<WifiNet> = v["networks"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|n| {
                    let ssid = n["ssid"].as_str()?.to_string();
                    (!ssid.is_empty()).then(|| WifiNet {
                        ssid,
                        security: n["security"].as_str().unwrap_or("psk").to_string(),
                        signal: n["signal"].as_u64().unwrap_or(0).min(4) as u8,
                        connected: n["connected"].as_bool().unwrap_or(false),
                        known: n["known"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    // Strongest first; the joined one on top.
    list.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.signal.cmp(&a.signal)));
    list
}

/// The Wi-Fi join job: (`running` | `done` | `failed`, message).
pub fn wifi_job(w: &Value, t: &crate::i18n::Texts) -> Option<(String, String)> {
    let j = &w["network"]["job"];
    let state = j["state"].as_str()?;
    let e = &j["error"];
    let words = match e["message"].as_str().filter(|_| state == "failed") {
        Some(m) => t.err(e["key"].as_str().unwrap_or_default(), m),
        None => j["message"].as_str().unwrap_or_default().to_string(),
    };
    Some((state.to_string(), words))
}

/// The Wi-Fi job as seen by a connect this screen asked for `secs`
/// seconds ago. alpd keeps the last job after it ends, so a job that has
/// run longer than our request is an older try and is not ours (it used to
/// hide the password form or repeat an old error at every state read).
/// Without `seconds_running` (an older alpd) the job counts as ours.
pub fn our_wifi_job(w: &Value, secs: u64, t: &crate::i18n::Texts) -> Option<(String, String)> {
    let ran = w["network"]["job"]["seconds_running"].as_u64();
    if ran.is_some_and(|r| r > secs + 2) {
        return None;
    }
    wifi_job(w, t)
}

/// The clock: seconds now (UTC), set from the internet, the hardware clock
/// answer (`local` | `utc`), and the chosen time zone (UTC when none).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Clock {
    pub now: u64,
    pub synced: bool,
    pub base: Option<String>,
    pub zone: Option<String>,
}

pub fn clock(w: &Value) -> Option<Clock> {
    let c = &w["clock"];
    Some(Clock {
        now: c["now"].as_u64()?,
        synced: c["synced"].as_bool().unwrap_or(false),
        base: c["base"].as_str().map(str::to_string),
        zone: w["prefs"]["time_zone"].as_str().map(str::to_string),
    })
}

/// A zone's name as shown ("America/New_York" → "America/New York").
pub fn zone_name(z: Option<&str>) -> String {
    z.map_or_else(|| "UTC".to_string(), |z| z.replace('_', " "))
}

/// The city of a time zone: "Etc/GMT-1" is "GMT-1",
/// "America/Argentina/Buenos_Aires" is "Buenos Aires"; none is "UTC".
pub fn zone_city(z: Option<&str>) -> String {
    z.and_then(|z| z.rsplit('/').next())
        .filter(|c| !c.is_empty())
        .map_or_else(|| "UTC".to_string(), |c| c.replace('_', " "))
}

/// "Japan, Tokyo" for each zone (demo 0.28), from tzdata's
/// `zone1970.tab` (the first country of the first column) and `iso3166.tab`
/// (the country's name). A zone whose country is not named keeps its city.
pub fn places(tab: &str, countries: &str) -> std::collections::HashMap<String, String> {
    let lines = |s: &'_ str| -> Vec<Vec<String>> {
        s.lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| l.split('\t').map(str::to_string).collect())
            .collect()
    };
    let names: std::collections::HashMap<String, String> = lines(countries)
        .into_iter()
        .filter_map(|c| Some((c.first()?.clone(), c.get(1)?.clone())))
        .collect();
    lines(tab)
        .into_iter()
        .filter_map(|c| {
            let (codes, zone) = (c.first()?, c.get(2)?);
            let city = zone_city(Some(zone));
            let label = match codes.split(',').next().and_then(|k| names.get(k)) {
                Some(n) if *n != city => format!("{n}, {city}"),
                _ => city,
            };
            Some((zone.clone(), label))
        })
        .collect()
}

/// The zone names from tzdata's `zone1970.tab` (third column), sorted.
pub fn zones(tab: &str) -> Vec<String> {
    let mut v: Vec<String> = tab
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split('\t').nth(2))
        .filter(|z| !z.is_empty() && z.contains('/'))
        .map(str::to_string)
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Does a zone match the search? By name (spaces and `_` alike) or by its
/// offset text such as "UTC+2".
pub fn zone_matches(zone: &str, offset: &str, q: &str) -> bool {
    let norm = |s: &str| s.to_lowercase().replace(['_', '/'], " ");
    let q = norm(q.trim());
    q.is_empty() || norm(zone).contains(&q) || offset.to_lowercase().contains(&q)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn texts() -> crate::i18n::Texts {
        crate::i18n::Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    #[test]
    fn a_zone_is_named_by_country_and_city() {
        let tab = "# comment\nJP\t+353916+1394441\tAsia/Tokyo\nCI,BF\t+0519-00402\tAfrica/Abidjan\nXX\t+0+0\tAmerica/New_York\nSG\t+0117+10351\tAsia/Singapore\n";
        let p = places(tab, "#c\nJP\tJapan\nCI\tCôte d'Ivoire\nSG\tSingapore\n");
        assert_eq!(p["Asia/Tokyo"], "Japan, Tokyo");
        assert_eq!(p["Africa/Abidjan"], "Côte d'Ivoire, Abidjan");
        assert_eq!(p["America/New_York"], "New York");
        assert_eq!(p["Asia/Singapore"], "Singapore");
        assert_eq!(p.len(), 4);
    }

    #[test]
    fn a_time_is_read_as_people_type_it() {
        for (s, want) in [
            ("09:05", (9, 5)),
            ("9:05", (9, 5)),
            (" 21.30 ", (21, 30)),
            ("0905", (9, 5)),
            ("905", (9, 5)),
            ("00:00", (0, 0)),
            ("23:59", (23, 59)),
        ] {
            assert_eq!(typed_time(s), Some(want), "{s}");
        }
        for bad in [
            "", "9", "95", "24:00", "12:60", "1:5", "123:00", "-1:20", "ab:cd", "1:2:3", "12345",
            "٠٩٠٥",
        ] {
            assert_eq!(typed_time(bad), None, "{bad}");
        }
    }

    #[test]
    fn who_set_the_time_is_said() {
        let w = |s: bool, h: bool, on: bool| json!({"clock": {"now": 1, "synced": s, "by_hand": h}, "network": {"online": on}});
        assert_eq!(time_from(&w(true, false, true)), TimeFrom::Internet);
        assert_eq!(
            time_from(&w(false, true, true)),
            TimeFrom::Hand { online: true }
        );
        assert_eq!(
            time_from(&w(false, true, false)),
            TimeFrom::Hand { online: false }
        );
        assert_eq!(time_from(&w(false, false, true)), TimeFrom::Unsure);
    }

    #[test]
    fn the_network_row_says_what_to_do() {
        let t =
            crate::i18n::Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        let say = |w: &Value| net_line(w, &t, None, false);
        let none = json!({"network": {"online": false}});
        assert!(needs_net(&none));
        assert_eq!(say(&none).chip, Some((t.t("options.net.none.chip"), false)));
        let wifi = json!({"network": {"online": false, "wifi_present": true}});
        assert!(!needs_net(&wifi));
        assert_eq!(
            (say(&wifi).words, say(&wifi).chip),
            (t.t("options.net.off"), None)
        );
        // A chip without its driver: the button waits for a network.
        let mut w = json!({"network": {"online": false, "drivers": [{"pci_id": "a:b", "installed": false}]}});
        assert!(needs_net(&w));
        assert_eq!(say(&w).driver, Some(("a:b".into(), false)));
        w["network"]["online"] = json!(true);
        assert_eq!(say(&w).driver, Some(("a:b".into(), true)));
        assert_eq!(
            net_line(&w, &t, None, true).driver,
            Some(("a:b".into(), false))
        );
        assert_eq!(net_line(&w, &t, Some("No."), false).words, "No.");
        w["network"]["drivers_job"] = json!({"state": "running", "message": "Downloading"});
        assert_eq!(say(&w).words, "Downloading");
        assert_eq!(say(&w).driver, Some(("a:b".into(), false)));
        w["network"]["drivers"][0]["installed"] = json!(true);
        assert_eq!(say(&w).chip, Some((t.t("welcome.net.ready"), true)));
    }

    #[test]
    fn checks_leave_out_the_network_line() {
        let w = json!({"hardware": {"checks": [
            {"id": "memory", "item": "Memory", "status": "ok", "value": "8 GB"},
            {"id": "wired_network", "item": "Network", "status": "note", "value": ""},
            {"id": "tpm", "item": "Security chip", "status": "note", "value": "none", "advice": "No chip."}
        ]}});
        let (c, pending) = checks(&w);
        assert!(!pending);
        assert_eq!(c.len(), 2);
        assert_eq!(c[1].advice, "No chip.");
        assert!(checks(&json!({"hardware": {"checks": [], "pending": true}})).1);
    }

    /// alpd says `fail` (alp-hw `Status::Fail`); the pages know `bad`.
    /// With `fail` unread, a 2 GB computer could go on with setup.
    #[test]
    fn a_failed_check_reads_as_bad() {
        let w = json!({"hardware": {"checks": [
            {"id": "memory", "item": "Memory", "status": "fail", "value": "2 GB"}
        ]}});
        assert_eq!(checks(&w).0[0].status, "bad");
        assert!(too_small(&checks(&w).0));
        let ok = json!({"hardware": {"checks": [
            {"id": "memory", "item": "Memory", "status": "ok", "value": "8 GB"}
        ]}});
        assert!(!too_small(&checks(&ok).0));
    }

    #[test]
    fn the_network_says_cable_wifi_waiting_or_none() {
        let port = |kind: &str, state: &str| json!({"kind": kind, "state": state, "ssid": "Home"});
        let w = |online: bool, ports: Vec<Value>| json!({"network": {"online": online, "ports": ports, "wifi_present": true}});
        assert_eq!(net(&w(true, vec![port("wired", "connected")])), Net::Cable);
        assert_eq!(
            net(&w(true, vec![port("wifi", "connected")])),
            Net::Wifi("Home".into())
        );
        assert_eq!(net(&w(false, vec![port("wired", "waiting")])), Net::Waiting);
        assert_eq!(
            net(&w(false, vec![port("wired", "off")])),
            Net::None { wifi_present: true }
        );
        assert_eq!(
            net(&json!({})),
            Net::None {
                wifi_present: false
            }
        );
    }

    #[test]
    fn networks_strongest_first_and_no_hidden_names() {
        let v = json!({"networks": [
            {"ssid": "Weak", "security": "psk", "signal": 1, "connected": false},
            {"ssid": "", "security": "psk", "signal": 4, "connected": false},
            {"ssid": "Strong", "security": "open", "signal": 4, "connected": false},
            {"ssid": "Mine", "security": "psk", "signal": 2, "connected": true}
        ]});
        let n: Vec<String> = networks(&v).into_iter().map(|n| n.ssid).collect();
        assert_eq!(n, ["Mine", "Strong", "Weak"]);
    }

    #[test]
    fn the_wifi_job_gives_the_error_when_it_failed() {
        let w = json!({"network": {"job": {"state": "failed", "message": "Connecting…",
            "error": {"message": "Wrong password."}}}});
        assert_eq!(
            wifi_job(&w, &texts()),
            Some(("failed".into(), "Wrong password.".into()))
        );
        let w = json!({"network": {"job": {"state": "failed",
            "error": {"key": "wifi.password_refused", "message": "Long."}}}});
        let short = "Signing in did not work. Check the password.";
        assert_eq!(
            wifi_job(&w, &texts()),
            Some(("failed".into(), short.into()))
        );
        assert_eq!(wifi_job(&json!({"network": {"job": null}}), &texts()), None);
    }

    #[test]
    fn an_old_wifi_job_is_not_ours() {
        let w = |ran: u64| {
            json!({"network": {"job": {"state": "done", "message": "Connected.",
            "seconds_running": ran}}})
        };
        // Left from a try 300 s ago: not ours, 5 s after our request.
        assert_eq!(our_wifi_job(&w(300), 5, &texts()), None);
        // Started after our request: ours.
        assert_eq!(
            our_wifi_job(&w(4), 5, &texts()),
            Some(("done".into(), "Connected.".into()))
        );
        // No age (older alpd): taken as ours.
        let old = json!({"network": {"job": {"state": "running", "message": "Joining"}}});
        assert_eq!(
            our_wifi_job(&old, 0, &texts()).map(|j| j.0).as_deref(),
            Some("running")
        );
    }

    #[test]
    fn zones_from_tzdata_and_search() {
        let tab = "# comment\nAA\t+3843-00908\tEtc/GMT-1\nUS\t+404251-0740023\tAmerica/New_York\tEastern\nXX\t+0\tEtc/GMT-1\n";
        assert_eq!(zones(tab), ["America/New_York", "Etc/GMT-1"]);
        assert!(zone_matches("America/New_York", "UTC-5", "new york"));
        assert!(zone_matches("Asia/Tokyo", "UTC+9", "utc+9"));
        assert!(!zone_matches("Asia/Tokyo", "UTC+9", "paris"));
        assert_eq!(zone_name(None), "UTC");
        assert_eq!(zone_name(Some("America/New_York")), "America/New York");
        assert_eq!(zone_city(None), "UTC");
        assert_eq!(zone_city(Some("Etc/GMT-1")), "GMT-1");
        assert_eq!(
            zone_city(Some("America/Argentina/Buenos_Aires")),
            "Buenos Aires"
        );
    }

    #[test]
    fn network_settings_show_the_phone_address_and_wifi() {
        let w = json!({
            "phone": {"server_url": "https://192.168.1.20"},
            "network": {"address": "192.168.1.20", "ports": [
                {"kind": "wired", "state": "connected"},
                {"kind": "wifi", "state": "connected", "ssid": "Home-Fiber"}]}
        });
        assert_eq!(phone_address(&w).as_deref(), Some("https://192.168.1.20"));
        assert_eq!(wifi_name(&w).as_deref(), Some("Home-Fiber"));
        let w =
            json!({"phone": {"server_url": ""}, "network": {"address": "10.0.0.5", "ports": []}});
        assert_eq!(phone_address(&w).as_deref(), Some("10.0.0.5"));
        assert_eq!(wifi_name(&w), None);
        assert_eq!(phone_address(&json!({})), None);
    }

    #[test]
    fn welcome_shows_a_row_only_for_what_is_wrong() {
        let c = |id: &str, status: &str| Check {
            id: id.into(),
            item: String::new(),
            status: status.into(),
            value: String::new(),
            advice: String::new(),
        };
        assert!(!wrong(&c("memory", "ok")));
        assert!(wrong(&c("memory", "bad")));
        assert!(wrong(&c("storage", "warn")));
        assert!(!wrong(&c("tpm", "warn")));
        assert!(!wrong(&c("tpm", "note")));
        assert!(wrong(&c("tpm", "bad")));
    }

    #[test]
    fn the_clock_and_its_zone() {
        let w = json!({"clock": {"now": 5, "synced": false, "base": "local"}, "prefs": {"time_zone": "Europe/Paris"}});
        let c = clock(&w).unwrap();
        assert_eq!(
            (c.now, c.synced, c.base.as_deref(), c.zone.as_deref()),
            (5, false, Some("local"), Some("Europe/Paris"))
        );
        assert!(clock(&json!({})).is_none());
    }
}

#[cfg(test)]
mod rating_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_computer_line_says_what_is_known() {
        let t = crate::i18n::Texts::load(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui/live/i18n"),
            "en",
        );
        let w = json!({"hardware": {"machine": "Lenovo ThinkPad",
            "specs": {"memory_bytes": 16_500_000_000_u64},
            "rating": {"score": 7, "label": "rating.excellent",
                "search": "rating.search.medium", "not_recommended": false}}});
        assert_eq!(
            computer_line(&w, &t),
            "Lenovo ThinkPad · 16 GB memory · rating 7 / 10"
        );
        assert_eq!(computer_line(&json!({}), &t), "Details");
    }

    #[test]
    fn the_rating_is_read_and_checked() {
        let w = json!({"hardware": {"rating": {"score": 7, "label": "rating.excellent",
            "search": "rating.search.medium", "not_recommended": false}}});
        let r = rating(&w).unwrap();
        assert_eq!(
            (r.score, r.label.as_str(), r.not_recommended),
            (7, "rating.excellent", false)
        );
        assert_eq!(rating(&json!({"hardware": {}})), None);
        // Out of range or an unknown key: not shown.
        let bad = json!({"hardware": {"rating": {"score": 11, "label": "rating.good", "search": "rating.search.none"}}});
        assert_eq!(rating(&bad), None);
        let bad = json!({"hardware": {"rating": {"score": 3, "label": "x", "search": "rating.search.none"}}});
        assert_eq!(rating(&bad), None);
    }

    #[test]
    fn a_phone_on_a_cable_leads_to_the_driver() {
        let w = |online: bool, installed: bool, state: &str| {
            json!({"network": {"online": online, "drivers": [{"installed": installed}],
                "drivers_job": {"state": state, "message": "m"}}})
        };
        let off = w(false, false, "none");
        assert_eq!(phone_net(&off, None), PhoneNet::Choose);
        assert_eq!(phone_net(&off, Some(true)), PhoneNet::Apple);
        assert_eq!(phone_net(&off, Some(false)), PhoneNet::Guide);
        // Goes on by itself, whatever was picked.
        for apple in [None, Some(false), Some(true)] {
            let on = phone_net(&w(true, false, "none"), apple);
            assert_eq!(on, PhoneNet::Online { driver: true });
        }
        let run = phone_net(&w(true, false, "running"), Some(false));
        assert_eq!(run, PhoneNet::Installing("m".into()));
        let bad = phone_net(&w(true, false, "failed"), Some(false));
        assert_eq!(bad, PhoneNet::Failed("m".into()));
        // The phone was pulled out: the steps again, not the old error.
        let gone = phone_net(&w(false, false, "failed"), Some(false));
        assert_eq!(gone, PhoneNet::Guide);
        assert_eq!(
            phone_net(&w(false, true, "done"), Some(false)),
            PhoneNet::Done
        );
        // No driver to install: only the internet.
        let only = json!({"network": {"online": true}});
        assert_eq!(phone_net(&only, None), PhoneNet::Online { driver: false });
    }
}
