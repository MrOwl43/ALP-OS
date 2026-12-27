// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sound on the computer itself (ADR 0059): the volume and where the sound
//! plays. PipeWire runs as its own user (`alp-sound.service` and the two
//! beside it); this module asks it with its own tools (`pw-dump`, `pw-cli`,
//! `wpctl`), run as that user, never as root.
//!
//! What a request can choose is one of the outputs PipeWire listed a moment
//! ago, by its id; the tools only ever get numbers from that list.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufReader, Read};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

/// PipeWire's socket folder (RuntimeDirectory= of alp-sound.service).
const RUN: &str = "/run/alp-sound";
const TEST_SOUND: &str = "/run/alp/test-sound.wav";
/// The demo's first position.
pub const VOLUME: u8 = 60;

/// The most one answer of PipeWire may hold: alpd is root and keeps the
/// archive running, so what other programs put into the sound system must
/// not fill its memory. A real one has 100 to 300 KB.
const MOST_BYTES: u64 = 8 << 20;
const MOST_OBJECTS: usize = 5000;
/// More outputs than this are no list to choose from.
const MOST_OUTPUTS: usize = 32;

/// One way out of the computer that something is connected to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// Card and port, or a sink of its own. Compared, never run.
    pub id: String,
    /// `speaker`, `headphones`, `hdmi`, `usb`, `line`, `digital`, `other`.
    pub kind: &'static str,
    /// What the monitor or the USB device calls itself, "" when unknown.
    pub detail: String,
    how: How,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum How {
    /// A port of a card: the card's object, the port, and the card's
    /// setting that brings the port up when another one is on now.
    Port {
        card: u64,
        route: u64,
        profile: Option<u64>,
        /// The port's PCMs, of which one belongs to the setting.
        pcms: Vec<u64>,
    },
    /// A sink without ports.
    Sink(u64),
}

/// What `pw-dump` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sound {
    pub outputs: Vec<Output>,
    /// The id of the output in use.
    pub output: Option<String>,
    /// Its volume in percent.
    pub volume: Option<u8>,
    /// PipeWire's own start: another number is another PipeWire.
    pub cookie: u64,
}

impl Sound {
    pub fn json(&self) -> Value {
        json!({
            "volume": self.volume,
            "output": self.output,
            "outputs": self.outputs.iter().map(|o| json!({
                "id": o.id, "kind": o.kind, "detail": o.detail,
            })).collect::<Vec<_>>(),
        })
    }
}

pub fn volume_ok(v: u64) -> Option<u8> {
    u8::try_from(v).ok().filter(|v| *v <= 100)
}

/// Is the sound system in this image?
pub fn supported() -> bool {
    [
        "/usr/bin/wpctl",
        "/usr/bin/pw-dump",
        "/usr/lib/systemd/system/alp-sound.service",
    ]
    .iter()
    .all(|p| Path::new(p).exists())
}

/// A port's `info`: `[n, key, value, key, value, ...]`.
fn info<'a>(route: &'a Value, key: &str) -> Option<&'a str> {
    let a = route["info"].as_array()?;
    a.get(1..)?
        .as_chunks::<2>()
        .0
        .iter()
        .find(|c| c[0] == *key)
        .and_then(|c| c[1].as_str())
}

/// The PCMs of a card's setting that play.
fn plays(profile: &Value) -> Vec<u64> {
    let mut out = Vec::new();
    for c in profile["classes"].as_array().into_iter().flatten() {
        // ["Audio/Sink", 1, "card.profile.devices", [3]]
        if c[0] == "Audio/Sink" {
            out.extend(numbers(&c[3]));
        }
    }
    out
}

fn numbers(v: &Value) -> Vec<u64> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect()
}

fn words(s: &str) -> String {
    crate::fail::display_safe(s.trim(), 60)
}

fn kind(port: Option<&str>, usb: bool) -> &'static str {
    match port.unwrap_or("") {
        "headphones" | "headset" | "handsfree" => "headphones",
        _ if usb => "usb",
        "speaker" => "speaker",
        "hdmi" => "hdmi",
        "line" => "line",
        "spdif" => "digital",
        _ => "other",
    }
}

/// The card's setting for a port: the one on now when it has the port,
/// else the best one that does. "pro-audio" gives raw channels: never.
fn setting(card: &Value, route: &Value) -> Option<(Option<u64>, Vec<u64>)> {
    let ok = numbers(&route["profiles"]);
    let pcms = |p: &Value| -> Vec<u64> {
        let mine = numbers(&route["devices"]);
        plays(p).into_iter().filter(|d| mine.contains(d)).collect()
    };
    let has = |p: &Value| {
        p["index"].as_u64().is_some_and(|i| ok.contains(&i))
            && p["name"] != "pro-audio"
            && !pcms(p).is_empty()
    };
    if let Some(now) = card["Profile"].get(0).filter(|p| has(p)) {
        return Some((None, pcms(now)));
    }
    card["EnumProfile"]
        .as_array()?
        .iter()
        .filter(|p| has(p) && p["available"] != "no")
        .max_by_key(|p| p["priority"].as_i64().unwrap_or(0))
        .map(|p| (p["index"].as_u64(), pcms(p)))
}

/// Reads one `pw-dump`.
pub fn parse(text: &str) -> Result<Sound, String> {
    let all: Vec<Value> = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(understand(&all))
}

fn understand(all: &[Value]) -> Sound {
    let is = |o: &Value, t: &str| o["type"] == *format!("PipeWire:Interface:{t}");
    let class = |o: &Value, c: &str| o["info"]["props"]["media.class"] == *c;
    let sinks: Vec<&Value> = all
        .iter()
        .filter(|o| is(o, "Node") && class(o, "Audio/Sink"))
        .collect();
    let default = all
        .iter()
        .filter(|o| is(o, "Metadata") && o["props"]["metadata.name"] == "default")
        .flat_map(|o| o["metadata"].as_array().into_iter().flatten())
        .find(|m| m["key"] == "default.audio.sink")
        .and_then(|m| m["value"]["name"].as_str());
    let sink = sinks
        .iter()
        .find(|s| default.is_some() && s["info"]["props"]["node.name"].as_str() == default);
    let sink_card = sink.and_then(|s| s["info"]["props"]["device.id"].as_u64());
    let sink_pcm = sink.and_then(|s| s["info"]["props"]["card.profile.device"].as_u64());

    let mut r = Sound {
        cookie: all
            .iter()
            .find(|o| is(o, "Core"))
            .and_then(|o| o["info"]["cookie"].as_u64())
            .unwrap_or(0),
        ..Sound::default()
    };
    let mut level = sink.map(|s| s["info"]["params"]["Props"][0]["channelVolumes"].clone());
    let mut with_ports = Vec::new();
    for card in all
        .iter()
        .filter(|o| is(o, "Device") && class(o, "Audio/Device"))
    {
        let (Some(id), props, params) = (
            card["id"].as_u64(),
            &card["info"]["props"],
            &card["info"]["params"],
        ) else {
            continue;
        };
        let usb = props["device.bus"] == "usb";
        let name = props["device.name"].as_str().unwrap_or("");
        // The port in use on the sink in use.
        let now = params["Route"].as_array().into_iter().flatten().find(|r| {
            r["direction"] == "Output"
                && sink_card == Some(id)
                && sink_pcm.is_some()
                && r["device"].as_u64() == sink_pcm
        });
        for route in params["EnumRoute"].as_array().into_iter().flatten() {
            if route["direction"] != "Output" {
                continue;
            }
            with_ports.push(id);
            let (Some(index), Some(port)) = (route["index"].as_u64(), route["name"].as_str())
            else {
                continue;
            };
            // Nothing is plugged in there. "unknown" is a socket that
            // cannot tell: it stays.
            if route["available"] == "no" {
                continue;
            }
            // A USB device lists a digital way out that it does not have.
            if usb && info(route, "port.type") == Some("spdif") {
                continue;
            }
            let Some((profile, pcms)) = setting(params, route) else {
                continue;
            };
            let kind = kind(info(route, "port.type"), usb);
            let detail = match kind {
                "hdmi" => info(route, "device.product.name"),
                "usb" | "headphones" if usb => props["device.description"].as_str(),
                _ => None,
            };
            let id_ = format!("{name}|{port}");
            if now.is_some_and(|n| n["index"].as_u64() == Some(index)) {
                r.output = Some(id_.clone());
                // One that says no number leaves the output's own.
                let own = now.map(|n| n["props"]["channelVolumes"].clone());
                if own.as_ref().is_some_and(|v| {
                    v.as_array()
                        .is_some_and(|a| a.iter().any(|x| x.as_f64().is_some()))
                }) {
                    level = own;
                }
            }
            r.outputs.push(Output {
                id: id_,
                kind,
                detail: words(detail.unwrap_or("")),
                how: How::Port {
                    card: id,
                    route: index,
                    profile,
                    pcms,
                },
            });
        }
    }
    for s in &sinks {
        let p = &s["info"]["props"];
        if p["device.id"]
            .as_u64()
            .is_some_and(|d| with_ports.contains(&d))
        {
            continue;
        }
        let (Some(id), Some(name)) = (s["id"].as_u64(), p["node.name"].as_str()) else {
            continue;
        };
        // WirePlumber's stand-in while there is no real one.
        if name == "auto_null" {
            continue;
        }
        if default == Some(name) {
            r.output = Some(name.to_string());
        }
        r.outputs.push(Output {
            id: name.to_string(),
            kind: kind(None, p["device.bus"] == "usb"),
            detail: words(p["node.description"].as_str().unwrap_or("")),
            how: How::Sink(id),
        });
    }
    // The one in use is never cut off.
    if let Some(at) = r
        .outputs
        .iter()
        .position(|o| Some(&o.id) == r.output.as_ref())
        .filter(|at| *at >= MOST_OUTPUTS)
    {
        r.outputs.swap(MOST_OUTPUTS - 1, at);
    }
    r.outputs.truncate(MOST_OUTPUTS);
    // The loudest channel, on the scale people hear (the cube root), as
    // wpctl shows it.
    r.volume = level
        .filter(|_| r.output.is_some())
        .and_then(|v| {
            v.as_array()?
                .iter()
                .filter_map(Value::as_f64)
                .reduce(f64::max)
        })
        .map(|v| (v.clamp(0.0, 1.0).cbrt() * 100.0).round() as u8);
    r
}

fn sound_ids() -> Option<(u32, u32)> {
    let m = fs::metadata(RUN).ok()?;
    // The folder belongs to alp-sound. root's: not started by its service.
    (m.uid() != 0).then_some((m.uid(), m.gid()))
}

/// A tool of the sound system, as its own user.
fn tool(seconds: Option<u8>, name: &str) -> Result<Command, String> {
    let (uid, gid) = sound_ids().ok_or("the sound system is not running")?;
    let mut c = match seconds {
        Some(s) => {
            let mut c = Command::new("/usr/bin/timeout");
            c.args(["-k", "1", &s.to_string(), "/usr/bin/setpriv"]);
            c
        }
        None => Command::new("/usr/bin/setpriv"),
    };
    c.arg(format!("--reuid={uid}"))
        .arg(format!("--regid={gid}"))
        .args(["--clear-groups", "--no-new-privs", "--pdeathsig=TERM", "--"])
        .arg(format!("/usr/bin/{name}"))
        .env_clear()
        .env("PIPEWIRE_RUNTIME_DIR", RUN)
        // The socket for programs that manage the sound: on the ordinary one
        // a program may only look and play.
        .env("PIPEWIRE_REMOTE", "pipewire-0-manager")
        .env("XDG_RUNTIME_DIR", RUN)
        .env("HOME", RUN)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null());
    Ok(c)
}

fn run(name: &str, args: &[&str]) -> Result<String, String> {
    let o = tool(Some(5), name)?
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(format!(
            "{name}: {}",
            crate::fail::display_safe(String::from_utf8_lossy(&o.stderr).trim(), 200)
        ))
    }
}

fn dump() -> Result<String, String> {
    let mut child = tool(Some(5), "pw-dump")?
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut text = String::new();
    let got = child
        .stdout
        .take()
        .ok_or("no output")?
        .take(MOST_BYTES)
        .read_to_string(&mut text);
    // At its end it is through; one that says too much is not waited for.
    if text.len() as u64 >= MOST_BYTES {
        let _ = child.kill();
    }
    let ended = child.wait();
    got.map_err(|e| e.to_string())?;
    match ended {
        Ok(s) if s.success() => Ok(text),
        Ok(s) => Err(format!("pw-dump: {s}")),
        Err(e) => Err(format!("pw-dump: {e}")),
    }
}

pub fn read() -> Result<Sound, String> {
    parse(&dump()?)
}

/// The setting a card has now.
fn profile_of(text: &str, card: u64) -> Option<u64> {
    let all: Vec<Value> = serde_json::from_str(text).ok()?;
    all.iter()
        .find(|o| o["id"].as_u64() == Some(card))
        .and_then(|o| o["info"]["params"]["Profile"][0]["index"].as_u64())
}

fn set_profile(card: u64, index: u64) -> Result<(), String> {
    run(
        "pw-cli",
        &[
            "set-param",
            &card.to_string(),
            "Profile",
            &format!("{{ index: {index}, save: false }}"),
        ],
    )
    .map(drop)
}

/// The card's output for one of `pcms`, and which of them it is.
fn sink_of(text: &str, card: u64, pcms: &[u64]) -> Result<Option<(u64, u64)>, String> {
    let all: Vec<Value> = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(all.iter().find_map(|o| {
        let p = &o["info"]["props"];
        let pcm = p["card.profile.device"].as_u64()?;
        (p["media.class"] == "Audio/Sink"
            && p["device.id"].as_u64() == Some(card)
            && pcms.contains(&pcm))
        .then(|| Some((o["id"].as_u64()?, pcm)))?
    }))
}

/// Plays through this output from now on. When that fails, a card that got
/// another setting for it gets its old one back.
pub fn choose(o: &Output) -> Result<(), String> {
    let before = match &o.how {
        How::Port {
            card,
            profile: Some(_),
            ..
        } => profile_of(&dump()?, *card).map(|p| (*card, p)),
        _ => None,
    };
    let done = switch(o);
    if done.is_err()
        && let Some((card, p)) = before
        && let Err(e) = set_profile(card, p)
    {
        eprintln!("alpd: sound: the card's old setting did not come back: {e}");
    }
    done
}

fn switch(o: &Output) -> Result<(), String> {
    let sink = match &o.how {
        How::Sink(id) => *id,
        How::Port {
            card,
            route,
            profile,
            pcms,
        } => {
            let card_s = card.to_string();
            if let Some(p) = profile {
                set_profile(*card, *p)?;
            }
            // After another setting the sink takes a moment.
            let by = std::time::Instant::now() + Duration::from_secs(5);
            let sink = loop {
                let sink = sink_of(&dump()?, *card, pcms)?;
                if sink.is_some() || std::time::Instant::now() >= by {
                    break sink;
                }
                std::thread::sleep(Duration::from_millis(150));
            };
            // The very device this sink plays on, not another of the card's.
            let (sink, pcm) = sink.ok_or("the output did not start")?;
            run(
                "pw-cli",
                &[
                    "set-param",
                    &card_s,
                    "Route",
                    &format!("{{ index: {route}, device: {pcm}, save: false }}"),
                ],
            )?;
            sink
        }
    };
    run("wpctl", &["set-default", &sink.to_string()]).map(drop)
}

/// Sets the volume of the output in use.
pub fn set_volume(percent: u8) -> Result<(), String> {
    // Asked once: a device plugged in between must not get half of it.
    const IN_USE: &str = "@DEFAULT_AUDIO_SINK@";
    let sink = run("wpctl", &["inspect", IN_USE])
        .ok()
        .and_then(|t| inspected(&t))
        .map_or(IN_USE.to_string(), |id| id.to_string());
    run(
        "wpctl",
        &["set-volume", &sink, &format!("{}%", percent.min(100))],
    )?;
    run("wpctl", &["set-mute", &sink, "0"]).map(drop)
}

/// `id 47, type PipeWire:Interface:Node`: the first line of `wpctl inspect`.
fn inspected(text: &str) -> Option<u32> {
    text.lines()
        .next()?
        .strip_prefix("id ")?
        .split(',')
        .next()?
        .trim()
        .parse()
        .ok()
}

/// Two soft tones, one after the other: 0.9 s, 48 kHz, 16 bit, mono.
fn test_wav() -> Vec<u8> {
    const RATE: u32 = 48_000;
    let tone = |hz: f64, seconds: f64| {
        let n = (f64::from(RATE) * seconds) as u32;
        (0..n).map(move |i| {
            let t = f64::from(i) / f64::from(RATE);
            // In and out within 30 ms, then fading: no clicks.
            let edge = (t / 0.03).min((seconds - t) / 0.03).min(1.0);
            let v = (t * hz * std::f64::consts::TAU).sin() * edge * (-3.0 * t).exp();
            (v * 0.5 * f64::from(i16::MAX)) as i16
        })
    };
    let data: Vec<u8> = tone(660.0, 0.35)
        .chain(tone(880.0, 0.55))
        .flat_map(i16::to_le_bytes)
        .collect();
    let len = data.len() as u32;
    let mut w = Vec::with_capacity(44 + data.len());
    w.extend(b"RIFF");
    w.extend((36 + len).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(RATE.to_le_bytes());
    w.extend((RATE * 2).to_le_bytes());
    w.extend(2u16.to_le_bytes());
    w.extend(16u16.to_le_bytes());
    w.extend(b"data");
    w.extend(len.to_le_bytes());
    w.extend(data);
    w
}

/// Plays the test sound and waits for its end.
pub fn test() -> Result<(), String> {
    let p = Path::new(TEST_SOUND);
    let wav = test_wav();
    if fs::metadata(p).map_or(true, |m| m.len() != wav.len() as u64) {
        let new = p.with_extension("new");
        fs::write(&new, wav)
            .and_then(|()| fs::rename(&new, p))
            .map_err(|e| e.to_string())?;
    }
    run("pw-play", &[TEST_SOUND]).map(drop)
}

/// PipeWire's own report of every change (`pw-dump --monitor`): lists of
/// the objects that changed, each one whole.
pub struct Changes {
    child: Child,
    lists: Lists,
    left: Arc<AtomicU64>,
    now: BTreeMap<u64, Value>,
}

type Lists = serde_json::StreamDeserializer<
    'static,
    serde_json::de::IoRead<Capped<BufReader<ChildStdout>>>,
    Vec<Value>,
>;

/// Reads until `left` is used up, then fails.
struct Capped<R> {
    from: R,
    left: Arc<AtomicU64>,
}

impl<R: Read> Read for Capped<R> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = self.from.read(b)?;
        let left = self.left.load(Ordering::Relaxed);
        if n as u64 > left {
            return Err(io::Error::other("more than PipeWire ever says"));
        }
        self.left.store(left - n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

impl Changes {
    pub fn follow() -> Result<Self, String> {
        let mut child = tool(None, "pw-dump")?
            .arg("--monitor")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let out = child.stdout.take().ok_or("no output")?;
        let left = Arc::new(AtomicU64::new(MOST_BYTES));
        let from = Capped {
            from: BufReader::new(out),
            left: Arc::clone(&left),
        };
        Ok(Changes {
            child,
            lists: serde_json::Deserializer::from_reader(from).into_iter(),
            left,
            now: BTreeMap::new(),
        })
    }

    /// Waits for the next change. None: PipeWire ended.
    pub fn wait(&mut self) -> Option<Sound> {
        self.left.store(MOST_BYTES, Ordering::Relaxed);
        let list = match self.lists.next()? {
            Ok(l) => l,
            Err(e) => {
                eprintln!("alpd: sound: no longer followed: {e}");
                return None;
            }
        };
        merge(&mut self.now, list);
        if self.now.len() > MOST_OBJECTS {
            eprintln!(
                "alpd: sound: no longer followed: {} objects",
                self.now.len()
            );
            return None;
        }
        Some(understand(&self.now.values().cloned().collect::<Vec<_>>()))
    }
}

/// The kinds [`understand`] reads. The others (programs, links, ports) are
/// not kept: only they grow with what runs (K047-01).
fn is_read(o: &Value) -> bool {
    ["Core", "Device", "Metadata", "Node"].iter().any(|t| {
        o["type"]
            .as_str()
            .and_then(|s| s.strip_prefix("PipeWire:Interface:"))
            == Some(t)
    })
}

/// An object that is gone comes as its number with no `info`.
fn merge(now: &mut BTreeMap<u64, Value>, list: Vec<Value>) {
    for o in list {
        let Some(id) = o["id"].as_u64() else { continue };
        if o["info"].is_null() && o["metadata"].is_null() {
            now.remove(&id);
        } else if is_read(&o) {
            now.insert(id, o);
        }
    }
}

impl Drop for Changes {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: &str = include_str!("../tests/data/sound-laptop.json");

    #[test]
    fn a_laptop_with_a_monitor_and_headphones_out() {
        let s = parse(LAPTOP).unwrap();
        let seen: Vec<(&str, &str)> = s
            .outputs
            .iter()
            .map(|o| (o.kind, o.detail.as_str()))
            .collect();
        // Nothing in the headphone socket, no monitor on the second HDMI.
        assert_eq!(
            seen,
            [
                ("speaker", ""),
                ("hdmi", "DELL U2415"),
                ("usb", "Jabra Speak 410")
            ]
        );
        assert_eq!(s.output.as_deref(), Some("alsa_card.pci|speaker-out"));
        // 0.216 is 60 percent for the ear.
        assert_eq!(s.volume, Some(60));
        assert_eq!(s.cookie, 7);
        // The speakers are on now; the monitor needs another setting of the
        // card, and not the one with raw channels.
        assert!(matches!(&s.outputs[0].how, How::Port { profile: None, pcms, .. } if pcms == &[3]));
        assert!(
            matches!(&s.outputs[1].how, How::Port { card: 45, route: 2, profile: Some(4), pcms } if pcms == &[5])
        );
        let j = s.json();
        assert_eq!(j["outputs"][1]["kind"], "hdmi");
        // No object numbers outside: they are nobody's business.
        assert!(!j.to_string().contains("route"));
    }

    #[test]
    fn changes_are_added_to_what_was_there() {
        let mut now = BTreeMap::new();
        merge(&mut now, serde_json::from_str(LAPTOP).unwrap());
        assert_eq!(now.len(), 6);
        // Another program came, and the USB speaker went.
        merge(
            &mut now,
            serde_json::from_str(
                r#"[{"id": 60, "type": "PipeWire:Interface:Client", "info": {}},
                    {"id": 46, "info": null}, {"id": 51, "info": null}, {"no": 1}]"#,
            )
            .unwrap(),
        );
        let s = understand(&now.values().cloned().collect::<Vec<_>>());
        assert_eq!(s.outputs.len(), 2);
        assert_eq!(s.volume, Some(60));
    }

    #[test]
    fn an_endless_answer_ends() {
        let left = Arc::new(AtomicU64::new(1000));
        let from = Capped {
            from: io::repeat(b'1'),
            left: Arc::clone(&left),
        };
        let mut lists = serde_json::Deserializer::from_reader(BufReader::with_capacity(
            100,
            Capped {
                from: b"[1] [2]".chain(from),
                left: Arc::new(AtomicU64::new(MOST_BYTES)),
            },
        ))
        .into_iter::<Vec<Value>>();
        assert_eq!(lists.next().unwrap().unwrap(), [json!(1)]);
        assert_eq!(lists.next().unwrap().unwrap(), [json!(2)]);
        assert!(lists.next().unwrap().is_err());
    }

    #[test]
    fn a_computer_without_sound_and_broken_answers() {
        assert_eq!(parse("[]").unwrap(), Sound::default());
        assert!(parse("").is_err());
        assert!(parse("{}").is_err());
        let dummy = r#"[{"id": 3, "type": "PipeWire:Interface:Node", "info": {"props":
            {"media.class": "Audio/Sink", "node.name": "auto_null"}}}]"#;
        assert!(parse(dummy).unwrap().outputs.is_empty());
        // Wrong types everywhere: nothing, and no crash.
        let odd = r#"[1, {"type": "PipeWire:Interface:Device", "id": 1, "info": {"props":
            {"media.class": "Audio/Device"}, "params": {"EnumRoute": [{"direction": "Output",
            "index": "x", "info": 3, "profiles": {}}], "Profile": 4}}}]"#;
        assert!(parse(odd).unwrap().outputs.is_empty());
    }

    #[test]
    fn the_test_sound_is_a_wav_file() {
        let w = test_wav();
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(w.len(), 44 + 2 * 43_200);
        assert_eq!(
            u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize,
            w.len() - 8
        );
        let loudest = w[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs())
            .max()
            .unwrap();
        assert!((8_000..17_000).contains(&loudest), "{loudest}");
    }

    #[test]
    fn a_volume_is_a_percentage() {
        assert_eq!(volume_ok(0), Some(0));
        assert_eq!(volume_ok(100), Some(100));
        assert_eq!(volume_ok(101), None);
        assert_eq!(volume_ok(356), None);
    }
}
