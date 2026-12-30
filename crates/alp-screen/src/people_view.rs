// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Gallery > People in photos: recognising family members in the photos
//! (ADR 0052, decision 8). Pure model, no GTK; the page is
//! `src/people_page.rs`, built from the 0.28 demo's Settings patterns.
//!
//! - One switch, off until the family turns it on. Turning it off erases
//!   every name and face group, after the password and the slide.
//! - "Is this Dana?" questions, one at a time: Yes, No, Not a face.
//! - Faces waiting for a name ("Who is this?").
//! - The people, each with Rename and Delete (password and slide). The
//!   warnings say that older backups of the photo service keep names for a
//!   while.
//!
//! alpd runs `alp-faces` for the screen (the paths in [`Action::path`] and
//! the arguments in [`Action::args`]) and serves one face picture per row
//! (`faces/face?asset=`), only for photos named in the last review. See
//! `docs/plans/0.3-faces-screens.md`.

use serde_json::{Value, json};

/// Longest name accepted, in characters (as `alp_faces::review::MAX_NAME`).
pub const MAX_NAME: usize = 60;

/// Suggested groups drawn before "Show more".
pub const GROUPS_SHOWN: usize = 12;

/// One face to show: a photo and the face's box in it, as shares (0 to 1)
/// of the picture's width and height.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceBox {
    pub asset: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    pub id: u64,
    pub name: String,
    pub photos: Option<u64>,
    pub hidden: bool,
    pub face: Option<FaceBox>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub id: String,
    pub faces: u64,
    pub face: Option<FaceBox>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub key: u64,
    pub person: u64,
    pub name: String,
    pub faces: u64,
    pub face: Option<FaceBox>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Review {
    pub people: Vec<Person>,
    pub groups: Vec<Group>,
    pub more_groups: u64,
    pub questions: Vec<Question>,
    pub photos_analysed: u64,
    /// Answers given since the last decision (the lists catch up at the
    /// next run).
    pub answered: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Off,
    On(Review),
}

fn face(v: &Value) -> Option<FaceBox> {
    let asset = v["asset"].as_str()?;
    // The id goes into a request path: a UUID only.
    if !is_uuid(asset) {
        return None;
    }
    let n = |k: &str| {
        v[k].as_f64()
            .filter(|x| x.is_finite())
            .map(|x| x.clamp(0.0, 1.0))
    };
    let (x, y) = (n("x")?, n("y")?);
    let (w, h) = (n("w")?.min(1.0 - x), n("h")?.min(1.0 - y));
    (w > 0.0 && h > 0.0).then(|| FaceBox {
        asset: asset.to_owned(),
        x,
        y,
        w,
        h,
    })
}

/// A photo service id: 8-4-4-4-12 hex digits.
pub fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// Reads alpd's answer to `faces/review` (the output of `alp-faces review`).
pub fn parse(v: &Value) -> Result<State, &'static str> {
    match v["enabled"].as_bool() {
        Some(false) => return Ok(State::Off),
        Some(true) => {}
        None => return Err("not a faces review"),
    }
    // Not a list at all: an unreadable answer, never "nobody".
    let list = |k: &str| match &v[k] {
        Value::Null => Ok(&[][..]),
        Value::Array(a) => Ok(&a[..]),
        _ => Err("not a faces review"),
    };
    let people = list("people")?
        .iter()
        .filter_map(|p| {
            Some(Person {
                id: p["id"].as_u64()?,
                name: p["name"].as_str()?.to_owned(),
                photos: p["photos"].as_u64(),
                hidden: p["hidden"].as_bool().unwrap_or(false),
                face: face(&p["face"]),
            })
        })
        .collect();
    let groups = list("groups")?
        .iter()
        .filter_map(|g| {
            let id = g["id"].as_str().filter(|s| is_uuid(s))?;
            Some(Group {
                id: id.to_owned(),
                faces: g["faces"].as_u64()?,
                face: face(&g["face"]),
            })
        })
        .collect();
    let questions = list("questions")?
        .iter()
        .filter_map(|q| {
            Some(Question {
                key: q["key"].as_u64()?,
                person: q["person"].as_u64()?,
                name: q["name"].as_str()?.to_owned(),
                faces: q["faces"].as_u64().unwrap_or(1),
                face: face(&q["face"]),
            })
        })
        .collect();
    Ok(State::On(Review {
        people,
        groups,
        more_groups: v["more_groups"].as_u64().unwrap_or(0),
        questions,
        photos_analysed: v["photos_analysed"].as_u64().unwrap_or(0),
        answered: v["answered"].as_bool().unwrap_or(false),
    }))
}

/// The family's answer to a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    Yes,
    No,
    NotAFace,
}

impl Reply {
    pub const ALL: [Reply; 3] = [Reply::Yes, Reply::No, Reply::NotAFace];

    pub fn word(self) -> &'static str {
        match self {
            Reply::Yes => "yes",
            Reply::No => "no",
            Reply::NotAFace => "not-a-face",
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Reply::Yes => "people3.q.yes",
            Reply::No => "people3.q.no",
            Reply::NotAFace => "people3.q.notface",
        }
    }
}

/// What the page asks alpd to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    TurnOn,
    TurnOff,
    Answer {
        key: u64,
        person: u64,
        reply: Reply,
    },
    NameGroup {
        group: String,
        name: String,
    },
    Rename {
        person: u64,
        name: String,
    },
    /// `person` is `into`, whose name stays.
    Merge {
        person: u64,
        into: u64,
    },
    Delete {
        person: u64,
        forget_faces: bool,
    },
}

impl Action {
    /// alpd's path for it (POST).
    pub fn path(&self) -> &'static str {
        match self {
            Action::TurnOn => "live/faces/on",
            Action::TurnOff => "live/faces/off",
            Action::Answer { .. } => "live/faces/answer",
            Action::NameGroup { .. } => "live/faces/name-group",
            Action::Rename { .. } => "live/faces/rename",
            Action::Merge { .. } => "live/faces/merge",
            Action::Delete { .. } => "live/faces/delete-person",
        }
    }

    pub fn body(&self) -> Value {
        match self {
            Action::TurnOn | Action::TurnOff => json!({}),
            // The person shown goes too: the question may have changed since.
            Action::Answer { key, person, reply } => {
                json!({"key": key, "person": person, "answer": reply.word()})
            }
            Action::NameGroup { group, name } => json!({"group": group, "name": name}),
            Action::Rename { person, name } => json!({"person": person, "name": name}),
            Action::Merge { person, into } => json!({"person": person, "into": into}),
            Action::Delete {
                person,
                forget_faces,
            } => json!({"person": person, "forget_faces": forget_faces}),
        }
    }

    /// Turning off and removing a person erase names: alpd checks the
    /// ALP-OS Password again (as for deleting photos), so the body carries it.
    pub fn needs_password(&self) -> bool {
        matches!(self, Action::TurnOff | Action::Delete { .. })
    }

    /// [`Action::body`] with the typed password, for [`Action::needs_password`].
    pub fn body_with_password(&self, password: &str) -> Value {
        let mut b = self.body();
        b["password"] = json!(password);
        b
    }

    /// The `alp-faces` arguments alpd runs for it (one argument each, no
    /// shell). Names were checked by [`clean_name`] on the screen; alpd
    /// checks them again, and `alp-faces` a third time.
    pub fn args(&self) -> Vec<String> {
        let s = |x: &str| x.to_owned();
        match self {
            Action::TurnOn => vec![s("on")],
            Action::TurnOff => vec![s("off")],
            Action::Answer { key, person, reply } => vec![
                s("answer"),
                key.to_string(),
                s(reply.word()),
                person.to_string(),
            ],
            Action::NameGroup { group, name } => vec![s("name-group"), group.clone(), name.clone()],
            Action::Rename { person, name } => vec![s("rename"), person.to_string(), name.clone()],
            Action::Merge { person, into } => {
                vec![s("merge"), person.to_string(), into.to_string()]
            }
            Action::Delete {
                person,
                forget_faces,
            } => {
                let mut a = vec![s("delete-person"), person.to_string()];
                if *forget_faces {
                    a.push(s("--forget-faces"));
                }
                a
            }
        }
    }
}

/// Characters that change the direction of the text around them. A name
/// with one could turn a whole sentence around (or hide part of it).
pub fn is_direction_mark(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A typed name, trimmed and checked; the error is a text key.
pub fn clean_name(s: &str) -> Result<String, &'static str> {
    let name = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err("people3.name.empty");
    }
    if name.chars().count() > MAX_NAME
        || name.chars().any(|c| c.is_control() || is_direction_mark(c))
    {
        return Err("people3.name.bad");
    }
    Ok(name)
}

/// A name to put inside a sentence: kept apart (first strong isolate), so
/// a right-to-left name in an English sentence, or the other way round, never
/// turns the sentence around or moves its full stop.
pub fn isolate(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !is_direction_mark(*c)).collect();
    format!("\u{2068}{clean}\u{2069}")
}

/// A name shown alone (a row's title): isolated, after a mark in the
/// page's direction, so the row stays aligned like the page whatever the
/// name's language.
pub fn title(name: &str, rtl: bool) -> String {
    format!(
        "{}{}",
        if rtl { '\u{200F}' } else { '\u{200E}' },
        isolate(name)
    )
}

/// The line under the switch, as a text key and its values.
pub fn summary(s: &State) -> (&'static str, Vec<(&'static str, String)>) {
    match s {
        State::Off => ("people3.off.sub", vec![]),
        State::On(r) if r.people.is_empty() && r.groups.is_empty() && r.more_groups == 0 => (
            "people3.looking",
            vec![("photos", r.photos_analysed.to_string())],
        ),
        State::On(r) => (
            "people3.summary",
            vec![
                ("people", r.people.len().to_string()),
                (
                    "groups",
                    (r.groups.len() as u64 + r.more_groups).to_string(),
                ),
            ],
        ),
    }
}

/// The question shown now (one at a time) and how many wait after it.
pub fn current_question(r: &Review) -> Option<(&Question, usize)> {
    r.questions.first().map(|q| (q, r.questions.len() - 1))
}

/// Groups drawn now, and whether a "Show more" button is needed.
pub fn groups_shown(r: &Review, all: bool) -> (&[Group], bool) {
    if all || r.groups.len() <= GROUPS_SHOWN {
        (&r.groups, false)
    } else {
        (&r.groups[..GROUPS_SHOWN], true)
    }
}

/// The text key for a count: the `.one` form for exactly one.
pub fn counted(key: &'static str, n: u64) -> &'static str {
    if n != 1 {
        return key;
    }
    match key {
        "people3.q.more" => "people3.q.more.one",
        "people3.group.count" => "people3.group.count.one",
        "people3.person.photos" => "people3.person.photos.one",
        "people3.groups.later" => "people3.groups.later.one",
        _ => key,
    }
}

/// The square to cut from a picture of `pw` x `ph` pixels to show `f`:
/// the face with a margin around it, kept inside the picture. Returns x, y
/// and the side, in pixels.
pub fn crop(f: &FaceBox, pw: u32, ph: u32) -> (u32, u32, u32) {
    let (pw_f, ph_f) = (f64::from(pw.max(1)), f64::from(ph.max(1)));
    let (fx, fy, fw, fh) = (f.x * pw_f, f.y * ph_f, f.w * pw_f, f.h * ph_f);
    let side = (fw.max(fh) * 1.6).max(1.0).min(pw_f.min(ph_f));
    let cx = fx + fw / 2.0;
    let cy = fy + fh / 2.0;
    let x = (cx - side / 2.0).clamp(0.0, pw_f - side);
    let y = (cy - side / 2.0).clamp(0.0, ph_f - side);
    (
        x.round() as u32,
        y.round() as u32,
        side.round().max(1.0) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
    const G: &str = "7c9e6679-7425-40de-944b-e07fc1f90ae7";

    fn sample() -> Value {
        json!({
            "enabled": true,
            "photos_analysed": 1200,
            "answered": true,
            "people": [
                {"id": 1, "name": "Dana", "photos": 31, "hidden": false,
                 "face": {"asset": A, "x": 0.4, "y": 0.2, "w": 0.1, "h": 0.15}},
                {"id": 2, "name": "σβΓα Ακρε", "photos": null, "hidden": false, "face": null}
            ],
            "groups": [
                {"id": G, "faces": 14, "face": {"asset": A, "x": 0.9, "y": 0.9, "w": 0.5, "h": 0.5}},
                {"id": "../etc", "faces": 3, "face": null}
            ],
            "more_groups": 5,
            "questions": [
                {"key": 77, "person": 1, "name": "Dana", "faces": 3,
                 "face": {"asset": "not-a-uuid", "x": 0.1, "y": 0.1, "w": 0.1, "h": 0.1}}
            ]
        })
    }

    #[test]
    fn reads_the_review() {
        let State::On(r) = parse(&sample()).unwrap() else {
            panic!("on")
        };
        assert_eq!(r.people.len(), 2);
        assert_eq!(r.people[0].photos, Some(31));
        assert_eq!(r.people[1].name, "σβΓα Ακρε");
        assert_eq!(r.people[1].face, None);
        // A bad group id is dropped; a box past the edge is cut to it.
        assert_eq!(r.groups.len(), 1);
        let f = r.groups[0].face.as_ref().unwrap();
        assert!((f.w - 0.1).abs() < 1e-9 && (f.h - 0.1).abs() < 1e-9);
        // A face with a bad photo id is not shown, the question still is.
        assert_eq!(r.questions[0].face, None);
        assert_eq!(r.questions[0].faces, 3);
        assert!(r.answered);
        assert_eq!(parse(&json!({"enabled": false})).unwrap(), State::Off);
        assert!(parse(&json!({})).is_err());
    }

    #[test]
    fn summary_lines() {
        assert_eq!(summary(&State::Off).0, "people3.off.sub");
        let s = parse(&sample()).unwrap();
        let (k, v) = summary(&s);
        assert_eq!(k, "people3.summary");
        assert_eq!(
            v,
            vec![("people", "2".to_owned()), ("groups", "6".to_owned())]
        );
        let empty = State::On(Review {
            photos_analysed: 40,
            ..Review::default()
        });
        assert_eq!(
            summary(&empty),
            ("people3.looking", vec![("photos", "40".to_owned())])
        );
    }

    #[test]
    fn actions_map_to_alpd_and_to_the_program() {
        let a = Action::Answer {
            key: 77,
            person: 1,
            reply: Reply::NotAFace,
        };
        assert_eq!(a.path(), "live/faces/answer");
        // alpd serves faces/ under /api/v1/live/ only ("Not found" in 0.3).
        for b in [Action::TurnOn, Action::TurnOff] {
            assert!(b.path().starts_with("live/faces/"));
        }
        assert_eq!(
            a.body(),
            json!({"key": 77, "person": 1, "answer": "not-a-face"})
        );
        assert_eq!(a.args(), ["answer", "77", "not-a-face", "1"]);
        let d = Action::Delete {
            person: 4,
            forget_faces: true,
        };
        assert_eq!(d.args(), ["delete-person", "4", "--forget-faces"]);
        let n = Action::NameGroup {
            group: G.into(),
            name: "Avi Cohen".into(),
        };
        // The name stays one argument, spaces and all.
        assert_eq!(n.args(), ["name-group", G, "Avi Cohen"]);
        assert_eq!(Action::TurnOff.args(), ["off"]);
        // Only the two that erase names carry the password.
        assert!(Action::TurnOff.needs_password() && d.needs_password());
        assert!(!a.needs_password() && !n.needs_password() && !Action::TurnOn.needs_password());
        assert_eq!(
            d.body_with_password("pw"),
            json!({"person": 4, "forget_faces": true, "password": "pw"})
        );
        assert_eq!(
            Action::TurnOff.body_with_password("pw"),
            json!({"password": "pw"})
        );
    }

    #[test]
    fn names_are_checked_like_the_program_does() {
        assert_eq!(clean_name("  Savta   Rina "), Ok("Savta Rina".into()));
        assert_eq!(clean_name("  "), Err("people3.name.empty"));
        assert_eq!(clean_name("a\nb"), Ok("a b".into()));
        assert_eq!(clean_name("a\u{1b}b"), Err("people3.name.bad"));
        assert_eq!(clean_name(&"x".repeat(61)), Err("people3.name.bad"));
    }

    #[test]
    fn names_never_turn_the_text_around() {
        let he = "σβΓα Ακρε";
        assert_eq!(isolate(he), "\u{2068}σβΓα Ακρε\u{2069}");
        // A sentence that starts with a right-to-left name still starts with the
        // English words' direction: the first strong letter outside the
        // isolate is Latin.
        let s = format!("{} was removed.", isolate(he));
        let first = s
            .trim_start_matches(|c: char| c != '\u{2069}')
            .chars()
            .find(|c| c.is_alphabetic());
        assert_eq!(first, Some('w'));
        assert_eq!(title(he, false), "\u{200E}\u{2068}σβΓα Ακρε\u{2069}");
        assert_eq!(title("Dana", true), "\u{200F}\u{2068}Dana\u{2069}");
        // Marks inside a stored name are dropped, typed ones refused.
        assert_eq!(isolate("a\u{202E}b"), "\u{2068}ab\u{2069}");
        assert_eq!(clean_name("a\u{202E}b"), Err("people3.name.bad"));
        assert_eq!(clean_name("x\u{2069}"), Err("people3.name.bad"));
    }

    #[test]
    fn one_question_at_a_time_and_groups_in_pages() {
        let State::On(mut r) = parse(&sample()).unwrap() else {
            panic!()
        };
        let (q, more) = current_question(&r).unwrap();
        assert_eq!((q.key, more), (77, 0));
        r.groups = (0..20)
            .map(|i| Group {
                id: format!("{i}"),
                faces: 1,
                face: None,
            })
            .collect();
        assert_eq!(groups_shown(&r, false).0.len(), GROUPS_SHOWN);
        assert!(groups_shown(&r, false).1);
        assert_eq!(groups_shown(&r, true), (&r.groups[..], false));
    }

    #[test]
    fn one_of_something_reads_right() {
        assert_eq!(
            counted("people3.person.photos", 1),
            "people3.person.photos.one"
        );
        assert_eq!(counted("people3.person.photos", 2), "people3.person.photos");
        assert_eq!(counted("people3.groups.more", 1), "people3.groups.more");
    }

    #[test]
    fn crops_are_square_and_inside_the_picture() {
        let f = FaceBox {
            asset: A.into(),
            x: 0.45,
            y: 0.4,
            w: 0.1,
            h: 0.2,
        };
        assert_eq!(crop(&f, 1000, 500), (420, 170, 160));
        // A face at the corner: the square moves in, it is not cut.
        let c = FaceBox {
            asset: A.into(),
            x: 0.0,
            y: 0.0,
            w: 0.05,
            h: 0.05,
        };
        assert_eq!(crop(&c, 1000, 1000), (0, 0, 80));
        // A huge face: no bigger than the picture's short side.
        let h = FaceBox {
            asset: A.into(),
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        };
        assert_eq!(crop(&h, 800, 600), (100, 0, 600));
    }
}
