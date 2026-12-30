// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the family sees and answers on the box's own screen (ADR 0052,
//! decision 8): the people, the suggested groups still waiting for a name,
//! and the "Is this <person>?" questions, with one face to show for each.
//!
//! The screen gets this through alpd as JSON (`alp-faces review`) and sends
//! the family's answers back as commands (`rename`, `name-group`,
//! `answer`). An answer changes the knowledge file at once; the next sync
//! decides again and writes the result to the photo service.
//!
//! The questions of the last decision are kept in `questions.txt`, next to
//! the knowledge file in the encrypted index:
//!
//! ```text
//! alp-faces-questions 1
//! q <person> <similarity in thousandths> <face>,<face>,...
//! ```
//!
//! A question is named by its first face and its person, so an answer still
//! finds the right one after the list changed, and never another one.
//!
//! While a sync runs (up to half an hour), the screen's answers do not wait
//! for it: they are added to `inbox.txt` ([`Pending`]), one line each, and
//! the running sync takes them in before it saves (the next one at its
//! start). The review hides what is already answered there.

use crate::family::{FaceId, Knowledge, PersonId, Question};
use crate::immich::{Api, ApiError, Map, is_uuid};
use crate::photos::Photos;
use crate::store::StoreError;
use std::collections::BTreeMap;
use std::fmt;

/// Where the questions live on the box (inside the encrypted index).
pub const QUESTIONS_PATH: &str = "/var/lib/alp-index/alp/faces/questions.txt";

const HEADER: &str = "alp-faces-questions 1";

/// Longest name accepted, in characters.
pub const MAX_NAME: usize = 60;

/// Suggested groups listed at once, largest first. The rest wait until
/// these are named.
pub const MAX_GROUPS: usize = 48;

#[derive(Debug)]
pub enum ReviewError {
    /// Empty, too long, or with a control character.
    BadName,
    NoSuchPerson(PersonId),
    /// The group was named or dropped since the screen read the list.
    NoSuchGroup,
    /// The question was answered or dropped since the screen read the list.
    NoSuchQuestion(FaceId),
    Api(ApiError),
}

impl fmt::Display for ReviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadName => write!(
                f,
                "a name needs 1 to {MAX_NAME} characters, no control or direction characters"
            ),
            Self::NoSuchPerson(p) => write!(f, "no person {p}"),
            Self::NoSuchGroup => write!(f, "that group is no longer suggested"),
            Self::NoSuchQuestion(q) => write!(f, "no open question for face {q}"),
            Self::Api(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ReviewError {}

impl From<ApiError> for ReviewError {
    fn from(e: ApiError) -> Self {
        Self::Api(e)
    }
}

/// A name as the family typed it: trimmed, inner spaces folded, checked.
pub fn clean_name(s: &str) -> Result<String, ReviewError> {
    let name = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let direction = |c: char| matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    if name.is_empty()
        || name.chars().count() > MAX_NAME
        || name.chars().any(|c| c.is_control() || direction(c))
    {
        return Err(ReviewError::BadName);
    }
    Ok(name)
}

/// One face to show: the photo and the face's box in it, each number a
/// share of the picture's width or height (0 to 1), so any size of the
/// photo can be cropped.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceRef {
    pub asset: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PersonRow {
    pub id: PersonId,
    pub name: String,
    /// Photos the photo service shows them in, after ALP's last write.
    pub photos: Option<usize>,
    pub hidden: bool,
    pub face: Option<FaceRef>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupRow {
    /// The group's id in the photo service (what `name-group` takes).
    pub id: String,
    pub faces: usize,
    pub face: Option<FaceRef>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuestionRow {
    /// The question's first face (what `answer` takes).
    pub key: FaceId,
    pub person: PersonId,
    pub name: String,
    /// Faces one answer covers (a burst of photos).
    pub faces: usize,
    pub face: Option<FaceRef>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Review {
    pub people: Vec<PersonRow>,
    pub groups: Vec<GroupRow>,
    /// Suggested groups not listed (beyond [`MAX_GROUPS`]).
    pub more_groups: usize,
    pub questions: Vec<QuestionRow>,
}

/// The page's lists. People are sorted by name, groups largest first.
#[must_use]
pub fn review(k: &Knowledge, map: &Map, photos: &Photos, questions: &[Question]) -> Review {
    let asset_of = photos.asset_of_faces();
    let face_ref = |f: FaceId| -> Option<FaceRef> {
        let asset = *asset_of.get(&f)?;
        let p = photos.get(asset)?;
        let s = p.faces.iter().find(|x| x.id == f)?;
        if ![s.x, s.y, s.w, s.h].iter().all(|v| v.is_finite()) {
            return None;
        }
        let (w, h) = (p.width.max(1) as f32, p.height.max(1) as f32);
        let x = (s.x / w).clamp(0.0, 1.0);
        let y = (s.y / h).clamp(0.0, 1.0);
        Some(FaceRef {
            asset: asset.to_owned(),
            x,
            y,
            w: (s.w / w).clamp(0.0, 1.0 - x),
            h: (s.h / h).clamp(0.0, 1.0 - y),
        })
    };
    // A face of each person: one the family confirmed, else one ALP drew.
    let mut shown: BTreeMap<PersonId, FaceId> = BTreeMap::new();
    for (f, p) in &k.confirmed {
        if asset_of.contains_key(f) {
            shown.entry(*p).or_insert(*f);
        }
    }
    let person_of_remote: BTreeMap<&str, PersonId> =
        map.people.iter().map(|(p, r)| (r.as_str(), *p)).collect();
    for (f, (_, rp)) in &map.faces {
        if let Some(p) = person_of_remote.get(rp.as_str())
            && asset_of.contains_key(f)
        {
            shown.entry(*p).or_insert(*f);
        }
    }

    let mut people: Vec<PersonRow> = k
        .people
        .iter()
        .map(|(id, p)| PersonRow {
            id: *id,
            name: p.name.clone(),
            photos: map.people.get(id).and_then(|r| map.counts.get(r)).copied(),
            hidden: p.hidden,
            face: shown.get(id).and_then(|f| face_ref(*f)),
        })
        .collect();
    people.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.id.cmp(&b.id))
    });

    // One that was given a name somebody has already waits for the next run
    // to go: shown again until then, it looked as if the name was refused
    // (field report 0.3.6).
    let open = |faces: &std::collections::BTreeSet<FaceId>| {
        faces.iter().any(|f| !k.confirmed.contains_key(f))
    };
    let mut groups: Vec<_> = map.groups.iter().filter(|(_, f)| open(f)).collect();
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
    let more_groups = groups.len().saturating_sub(MAX_GROUPS);
    let groups = groups
        .into_iter()
        .take(MAX_GROUPS)
        .map(|(id, faces)| GroupRow {
            id: id.clone(),
            faces: faces.len(),
            face: faces.iter().find_map(|f| face_ref(*f)),
        })
        .collect();

    let questions = questions
        .iter()
        .filter_map(|q| {
            let key = *q.faces.first()?;
            let p = k.people.get(&q.person)?;
            Some(QuestionRow {
                key,
                person: q.person,
                name: p.name.clone(),
                faces: q.faces.len(),
                face: face_ref(key),
            })
        })
        .collect();
    Review {
        people,
        groups,
        more_groups,
        questions,
    }
}

/// Renames a person here and in the photo service.
pub fn rename(
    api: &mut dyn Api,
    map: &Map,
    k: &mut Knowledge,
    person: PersonId,
    name: &str,
) -> Result<(), ReviewError> {
    let name = clean_name(name)?;
    if !k.people.contains_key(&person) {
        return Err(ReviewError::NoSuchPerson(person));
    }
    // The service first: if it fails, nothing changed, and the next sync
    // does not read the old name back as the family's choice.
    if let Some(rid) = map.people.get(&person) {
        match api.rename_person(rid, &name) {
            // Deleted in the app a moment ago: the next sync reads that.
            Err(e) if e.gone() => {}
            r => r?,
        }
    }
    let _ = k.rename(person, &name);
    Ok(())
}

/// Names a suggested group. A name that is already a person's (letter case
/// and spaces aside) adds the group's faces to that person; otherwise the
/// group becomes a new person. Every face of the group counts as confirmed.
pub fn name_group(
    api: &mut dyn Api,
    map: &mut Map,
    k: &mut Knowledge,
    group: &str,
    name: &str,
) -> Result<PersonId, ReviewError> {
    let name = clean_name(name)?;
    if !is_uuid(group) {
        return Err(ReviewError::NoSuchGroup);
    }
    let faces = map
        .groups
        .get(group)
        .cloned()
        .ok_or(ReviewError::NoSuchGroup)?;
    let same = |a: &str| a.to_lowercase() == name.to_lowercase();
    let existing = k
        .people
        .iter()
        .find(|(_, p)| same(&p.name))
        .map(|(id, _)| *id);
    let person = if let Some(p) = existing {
        // The group's faces move to the person at the next sync, and the
        // emptied group goes then.
        p
    } else {
        match api.rename_person(group, &name) {
            Err(e) if e.gone() => return Err(ReviewError::NoSuchGroup),
            r => r?,
        }
        let p = k.new_person(&name);
        map.groups.remove(group);
        map.people.insert(p, group.to_owned());
        p
    };
    for f in &faces {
        let _ = k.confirm(*f, person);
    }
    Ok(person)
}

/// The family's answer to "Is this <person>?".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    NotAFace,
}

impl Answer {
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "yes" => Some(Self::Yes),
            "no" => Some(Self::No),
            "not-a-face" => Some(Self::NotAFace),
            _ => None,
        }
    }
}

/// Is the question about `key` still the one about `person`? `None`: whoever
/// it is about (an older inbox line, or the program run by hand).
fn is_about(q: &Question, key: FaceId, person: Option<PersonId>) -> bool {
    q.faces.first() == Some(&key) && person.is_none_or(|p| q.person == p)
}

/// Whether that question is asked at all.
#[must_use]
pub fn asks(questions: &[Question], key: FaceId, person: Option<PersonId>) -> bool {
    questions.iter().any(|q| is_about(q, key, person))
}

/// Who `person` is after these merges (from, into): an answer names the
/// person that the screen still showed.
#[must_use]
pub fn now_is(merged: &[(PersonId, PersonId)], person: PersonId) -> PersonId {
    merged
        .iter()
        .fold(person, |p, (from, into)| if p == *from { *into } else { p })
}

/// Applies an answer to every face of the question named by `key` and
/// `person`, and removes the question.
pub fn answer(
    k: &mut Knowledge,
    questions: &mut Vec<Question>,
    key: FaceId,
    person: Option<PersonId>,
    a: Answer,
) -> Result<(), ReviewError> {
    let i = questions
        .iter()
        .position(|q| is_about(q, key, person))
        .ok_or(ReviewError::NoSuchQuestion(key))?;
    // The question stays when it could not be answered.
    if a == Answer::Yes && !k.people.contains_key(&questions[i].person) {
        return Err(ReviewError::NoSuchPerson(questions[i].person));
    }
    let q = questions.remove(i);
    for f in &q.faces {
        match a {
            Answer::Yes => {
                k.confirm(*f, q.person)
                    .map_err(|_| ReviewError::NoSuchPerson(q.person))?;
            }
            Answer::No => k.reject(*f, q.person),
            Answer::NotAFace => k.mark_not_a_face(*f),
        }
    }
    Ok(())
}

#[must_use]
pub fn encode_questions(qs: &[Question]) -> String {
    let mut s = format!("{HEADER}\n");
    for q in qs {
        let faces: Vec<String> = q.faces.iter().map(ToString::to_string).collect();
        let milli = (q.similarity.clamp(-1.0, 1.0) * 1000.0).round() as i32;
        s.push_str(&format!("q {} {milli} {}\n", q.person, faces.join(",")));
    }
    s
}

pub fn decode_questions(text: &str) -> Result<Vec<Question>, StoreError> {
    let bad = |line: usize, reason| StoreError::Format { line, reason };
    let mut lines = text.lines().enumerate();
    match lines.next() {
        Some((_, HEADER)) => {}
        _ => return Err(bad(1, "not a version-1 questions file")),
    }
    let mut out = Vec::new();
    for (i, l) in lines {
        if l.is_empty() {
            continue;
        }
        let f: Vec<&str> = l.split(' ').collect();
        let [q, person, milli, faces] = f.as_slice() else {
            return Err(bad(i + 1, "wrong number of fields"));
        };
        if *q != "q" {
            return Err(bad(i + 1, "unknown record"));
        }
        let faces: Vec<FaceId> = faces
            .split(',')
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map_err(|_| bad(i + 1, "bad face number"))?;
        if faces.is_empty() {
            return Err(bad(i + 1, "no faces"));
        }
        out.push(Question {
            faces,
            person: person
                .parse()
                .map_err(|_| bad(i + 1, "bad person number"))?,
            similarity: milli
                .parse::<i32>()
                .map_err(|_| bad(i + 1, "bad similarity"))? as f32
                / 1000.0,
        });
    }
    Ok(out)
}

/// An answer given while the face files were busy, kept in `inbox.txt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pending {
    /// The face, the answer and the person the question asked about (none
    /// in a line written by an older version).
    Answer(FaceId, Answer, Option<PersonId>),
    NameGroup(String, String),
    Rename(PersonId, String),
    Delete(PersonId, bool),
    /// The first is the second, whose name stays.
    Merge(PersonId, PersonId),
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(h: &str) -> Option<String> {
    if !h.len().is_multiple_of(2) {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(h.get(i..i + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

impl Pending {
    /// One line, names as UTF-8 hex (no spaces or line breaks inside).
    #[must_use]
    pub fn encode(&self) -> String {
        match self {
            Self::Answer(k, a, person) => {
                let w = match a {
                    Answer::Yes => "yes",
                    Answer::No => "no",
                    Answer::NotAFace => "not-a-face",
                };
                match person {
                    Some(p) => format!("answer {k} {w} {p}"),
                    None => format!("answer {k} {w}"),
                }
            }
            Self::NameGroup(g, n) => format!("name {g} {}", hex(n)),
            Self::Rename(p, n) => format!("rename {p} {}", hex(n)),
            Self::Delete(p, forget) => format!("delete {p} {}", u8::from(*forget)),
            Self::Merge(from, into) => format!("merge {from} {into}"),
        }
    }

    /// The lines of an inbox; a damaged line (a half-written last one) is
    /// skipped.
    #[must_use]
    pub fn decode_all(text: &str) -> Vec<Self> {
        text.lines().filter_map(Self::decode).collect()
    }

    fn decode(l: &str) -> Option<Self> {
        let f: Vec<&str> = l.split(' ').collect();
        match f.as_slice() {
            ["answer", k, w] => Some(Self::Answer(k.parse().ok()?, Answer::parse(w)?, None)),
            ["answer", k, w, p] => Some(Self::Answer(
                k.parse().ok()?,
                Answer::parse(w)?,
                Some(p.parse().ok()?),
            )),
            ["name", g, n] if is_uuid(g) => Some(Self::NameGroup(
                (*g).to_owned(),
                clean_name(&unhex(n)?).ok()?,
            )),
            ["rename", p, n] => Some(Self::Rename(p.parse().ok()?, clean_name(&unhex(n)?).ok()?)),
            ["delete", p, f @ ("0" | "1")] => Some(Self::Delete(p.parse().ok()?, *f == "1")),
            ["merge", from, into] => Some(Self::Merge(from.parse().ok()?, into.parse().ok()?)),
            _ => None,
        }
    }
}

/// Ends a half line (a power cut), so that what follows is not joined to it.
pub fn end_line(text: &mut String) {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
}

/// Adds a line to the inbox.
pub fn append(path: &std::path::Path, p: &Pending) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    let mut line = format!("{}\n", p.encode());
    if f.metadata()?.len() > 0 {
        let mut last = [0];
        f.seek(SeekFrom::End(-1))?;
        f.read_exact(&mut last)?;
        // A power cut left half a line: this one starts its own.
        if last != *b"\n" {
            line.insert(0, '\n');
        }
    }
    f.write_all(line.as_bytes())?;
    f.sync_all()
}

/// Hides from the page what waits in the inbox: answered questions, named
/// groups, removed people; a renamed person shows the new name.
pub fn hide_pending(r: &mut Review, pending: &[Pending]) {
    let mut merged = Vec::new();
    for p in pending {
        match p {
            Pending::Answer(k, _, person) => r
                .questions
                .retain(|q| q.key != *k || person.is_some_and(|p| q.person != now_is(&merged, p))),
            Pending::NameGroup(g, _) => r.groups.retain(|x| x.id != *g),
            Pending::Rename(id, n) => {
                for x in r.people.iter_mut().filter(|x| x.id == *id) {
                    n.clone_into(&mut x.name);
                }
            }
            Pending::Delete(id, _) => {
                r.people.retain(|x| x.id != *id);
                r.questions.retain(|q| q.person != *id);
            }
            Pending::Merge(from, into) => {
                let Some(name) = r
                    .people
                    .iter()
                    .find(|x| x.id == *into)
                    .map(|x| x.name.clone())
                else {
                    continue;
                };
                let before = r.people.len();
                r.people.retain(|x| x.id != *from || from == into);
                if r.people.len() < before {
                    merged.push((*from, *into));
                }
                for q in r.questions.iter_mut().filter(|q| q.person == *from) {
                    q.person = *into;
                    q.name.clone_from(&name);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photos::{Photo, StoredFace};
    use std::collections::BTreeSet;

    const G: &str = "11111111-1111-4111-8111-111111111111";
    const P: &str = "22222222-2222-4222-8222-222222222222";

    #[derive(Default)]
    struct Names(BTreeMap<String, String>, bool);

    impl Api for Names {
        fn people(&mut self) -> Result<Vec<crate::immich::RemotePerson>, ApiError> {
            unreachable!()
        }
        fn person_name(&mut self, _: &str) -> Result<String, ApiError> {
            unreachable!()
        }
        fn create_person(&mut self, _: &str) -> Result<String, ApiError> {
            unreachable!()
        }
        fn delete_person(&mut self, _: &str) -> Result<(), ApiError> {
            unreachable!()
        }
        fn faces(&mut self, _: &str) -> Result<Vec<crate::immich::RemoteFace>, ApiError> {
            unreachable!()
        }
        fn create_face(
            &mut self,
            _: &str,
            _: &str,
            _: (u32, u32),
            _: [i64; 4],
        ) -> Result<(), ApiError> {
            unreachable!()
        }
        fn reassign_face(&mut self, _: &str, _: &str) -> Result<(), ApiError> {
            unreachable!()
        }
        fn delete_face(&mut self, _: &str) -> Result<(), ApiError> {
            unreachable!()
        }
        fn assets(
            &mut self,
            _: u32,
        ) -> Result<(Vec<crate::immich::RemoteAsset>, Option<u32>), ApiError> {
            unreachable!()
        }
        fn preview(&mut self, _: &str) -> Result<Vec<u8>, ApiError> {
            unreachable!()
        }
        fn person_asset_count(&mut self, _: &str) -> Result<usize, ApiError> {
            unreachable!()
        }
        fn merge_people(&mut self, _: &str, _: &str) -> Result<(), ApiError> {
            unreachable!()
        }
        fn rename_person(&mut self, id: &str, name: &str) -> Result<(), ApiError> {
            if self.1 {
                return Err(ApiError::new("down"));
            }
            self.0.insert(id.to_owned(), name.to_owned());
            Ok(())
        }
    }

    fn face(id: FaceId, x: f32) -> StoredFace {
        StoredFace {
            id,
            x,
            y: 50.0,
            w: 100.0,
            h: 200.0,
            score: 0.9,
            turn: 0.0,
            good: true,
            embedding: vec![1; 4],
        }
    }

    fn photos() -> Photos {
        let mut p = Photos::default();
        p.put(
            "a1",
            Photo {
                checksum: "c".into(),
                taken_at: None,
                width: 1000,
                height: 500,
                faces: vec![face(1, 100.0), face(2, 950.0)],
            },
        );
        p
    }

    #[test]
    fn names_are_cleaned_and_checked() {
        assert_eq!(clean_name("  Savta   Rina ").unwrap(), "Savta Rina");
        assert_eq!(clean_name("σβΓα Ακρε").unwrap(), "σβΓα Ακρε");
        assert!(clean_name("   ").is_err());
        assert!(clean_name("a\u{7}b").is_err());
        // Marks that turn text around (they could hide part of a name).
        assert!(clean_name("a\u{202E}b").is_err());
        assert!(clean_name("a\u{2066}b").is_err());
        assert!(clean_name(&"x".repeat(MAX_NAME + 1)).is_err());
        assert!(clean_name(&"Β".repeat(MAX_NAME)).is_ok());
    }

    #[test]
    fn boxes_are_shares_of_the_picture_and_stay_inside_it() {
        let mut k = Knowledge::default();
        let dana = k.new_person("Dana");
        k.confirm(2, dana).unwrap();
        let r = review(&k, &Map::default(), &photos(), &[]);
        let f = r.people[0].face.clone().unwrap();
        assert_eq!(f.asset, "a1");
        assert!((f.x - 0.95).abs() < 1e-6 && (f.y - 0.1).abs() < 1e-6);
        // 100 px wide from 950 of 1000: cut at the edge.
        assert!((f.w - 0.05).abs() < 1e-6);
        assert!((f.h - 0.4).abs() < 1e-6);
    }

    #[test]
    fn the_page_lists_people_groups_and_questions() {
        let mut k = Knowledge::default();
        let dana = k.new_person("dana");
        let avi = k.new_person("Avi");
        let mut map = Map::default();
        map.people.insert(dana, P.into());
        map.counts.insert(P.into(), 12);
        map.faces.insert(1, ("f1".into(), P.into()));
        map.groups.insert(G.into(), BTreeSet::from([2]));
        let qs = vec![Question {
            faces: vec![2, 7],
            person: avi,
            similarity: 0.41,
        }];
        let r = review(&k, &map, &photos(), &qs);
        assert_eq!(
            r.people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["Avi", "dana"]
        );
        assert_eq!(r.people[1].photos, Some(12));
        assert_eq!(r.people[1].face.as_ref().unwrap().asset, "a1");
        assert_eq!(r.people[0].face, None);
        assert_eq!(r.groups.len(), 1);
        assert_eq!(r.groups[0].faces, 1);
        assert_eq!(r.questions[0].key, 2);
        assert_eq!(r.questions[0].name, "Avi");
        assert_eq!(r.questions[0].faces, 2);
    }

    #[test]
    fn naming_a_group_makes_a_person_of_it() {
        let mut k = Knowledge::default();
        let mut map = Map::default();
        map.groups.insert(G.into(), BTreeSet::from([1, 2]));
        let mut api = Names::default();
        let p = name_group(&mut api, &mut map, &mut k, G, " Rina ").unwrap();
        assert_eq!(api.0[G], "Rina");
        assert_eq!(k.people[&p].name, "Rina");
        assert_eq!(map.people[&p], G);
        assert!(map.groups.is_empty());
        assert_eq!(k.confirmed.get(&1), Some(&p));
        assert_eq!(k.confirmed.get(&2), Some(&p));
    }

    #[test]
    fn a_known_name_adds_the_group_to_that_person() {
        let mut k = Knowledge::default();
        let rina = k.new_person("Rina");
        let mut map = Map::default();
        map.groups.insert(G.into(), BTreeSet::from([5]));
        let mut api = Names::default();
        assert_eq!(
            name_group(&mut api, &mut map, &mut k, G, "rina").unwrap(),
            rina
        );
        assert!(api.0.is_empty());
        assert_eq!(k.people.len(), 1);
        assert_eq!(k.confirmed.get(&5), Some(&rina));
        // The group stays until the next sync moves its faces, but nobody is
        // asked for its name again.
        assert!(map.groups.contains_key(G));
        assert!(review(&k, &map, &photos(), &[]).groups.is_empty());
    }

    #[test]
    fn a_failed_rename_changes_nothing() {
        let mut k = Knowledge::default();
        let p = k.new_person("Dana");
        let mut map = Map::default();
        map.people.insert(p, P.into());
        let mut api = Names(BTreeMap::new(), true);
        assert!(rename(&mut api, &map, &mut k, p, "Dina").is_err());
        assert_eq!(k.people[&p].name, "Dana");
        map.groups.insert(G.into(), BTreeSet::from([1]));
        assert!(name_group(&mut api, &mut map, &mut k, G, "Avi").is_err());
        assert_eq!(k.people.len(), 1);
        assert!(map.groups.contains_key(G));
        api.1 = false;
        rename(&mut api, &map, &mut k, p, "Dina").unwrap();
        assert_eq!(
            (api.0[P].as_str(), k.people[&p].name.as_str()),
            ("Dina", "Dina")
        );
    }

    #[test]
    fn a_gone_group_or_person_is_reported() {
        let mut k = Knowledge::default();
        let mut map = Map::default();
        let mut api = Names::default();
        assert!(matches!(
            name_group(&mut api, &mut map, &mut k, G, "Avi"),
            Err(ReviewError::NoSuchGroup)
        ));
        assert!(matches!(
            name_group(&mut api, &mut map, &mut k, "../x", "Avi"),
            Err(ReviewError::NoSuchGroup)
        ));
        assert!(matches!(
            rename(&mut api, &map, &mut k, 9, "Avi"),
            Err(ReviewError::NoSuchPerson(9))
        ));
    }

    #[test]
    fn answers_cover_the_whole_burst() {
        let mut k = Knowledge::default();
        let avi = k.new_person("Avi");
        let q = |faces: Vec<FaceId>| Question {
            faces,
            person: avi,
            similarity: 0.4,
        };
        let mut qs = vec![q(vec![1, 2]), q(vec![3]), q(vec![4])];
        answer(&mut k, &mut qs, 1, None, Answer::Yes).unwrap();
        answer(&mut k, &mut qs, 3, None, Answer::No).unwrap();
        answer(&mut k, &mut qs, 4, None, Answer::NotAFace).unwrap();
        assert!(qs.is_empty());
        assert_eq!((k.confirmed[&1], k.confirmed[&2]), (avi, avi));
        assert!(k.rejected.contains(&(3, avi)));
        assert!(k.not_faces.contains(&4));
        assert!(matches!(
            answer(&mut k, &mut qs, 1, None, Answer::Yes),
            Err(ReviewError::NoSuchQuestion(1))
        ));
        assert_eq!(Answer::parse("not-a-face"), Some(Answer::NotAFace));
        assert_eq!(Answer::parse("maybe"), None);
    }

    #[test]
    fn the_inbox_round_trips_and_skips_damaged_lines() {
        let all = vec![
            Pending::Answer(7, Answer::NotAFace, Some(2)),
            Pending::NameGroup(G.into(), "σβΓα Ακρε".into()),
            Pending::Rename(3, "Avi Cohen".into()),
            Pending::Delete(4, true),
            Pending::Merge(4, 3),
        ];
        let mut text: String = all.iter().map(|p| p.encode() + "\n").collect();
        assert!(!text.trim_end().contains("  "));
        text.push_str("name ../x 41\nrename 3 zz\nanswer 9 maybe\ndelete 4 2\nansw");
        assert_eq!(Pending::decode_all(&text), all);
    }

    #[test]
    fn the_page_hides_what_waits_in_the_inbox() {
        let mut k = Knowledge::default();
        let dana = k.new_person("Dana");
        let avi = k.new_person("Avi");
        let mut map = Map::default();
        map.groups.insert(G.into(), BTreeSet::from([2]));
        let qs = vec![
            Question {
                faces: vec![2],
                person: avi,
                similarity: 0.4,
            },
            Question {
                faces: vec![1],
                person: dana,
                similarity: 0.4,
            },
        ];
        let mut r = review(&k, &map, &photos(), &qs);
        hide_pending(
            &mut r,
            &[
                Pending::Answer(2, Answer::Yes, Some(avi)),
                Pending::NameGroup(G.into(), "Rina".into()),
                Pending::Rename(avi, "Avraham".into()),
                Pending::Delete(dana, false),
            ],
        );
        assert!(r.questions.is_empty() && r.groups.is_empty());
        assert_eq!(r.people.len(), 1);
        assert_eq!(r.people[0].name, "Avraham");
    }

    /// An answer is for the person it was asked about, whoever the face's
    /// question names now.
    #[test]
    fn an_answer_about_another_person_is_refused() {
        let mut k = Knowledge::default();
        let dana = k.new_person("Dana");
        let avi = k.new_person("Avi");
        let mut qs = vec![Question {
            faces: vec![1],
            person: avi,
            similarity: 0.4,
        }];
        assert!(answer(&mut k, &mut qs, 1, Some(dana), Answer::Yes).is_err());
        assert!(k.confirmed.is_empty() && qs.len() == 1);
        let line = Pending::Answer(1, Answer::Yes, Some(dana));
        assert_eq!(line.encode(), format!("answer 1 yes {dana}"));
        assert_eq!(Pending::decode_all(&(line.encode() + "\n")), [line]);
        // A line an older version wrote still reads.
        assert_eq!(
            Pending::decode_all("answer 1 no\n"),
            [Pending::Answer(1, Answer::No, None)]
        );
    }

    /// After a power cut the inbox can end in half a line.
    #[test]
    fn a_half_line_does_not_swallow_the_next_answer() {
        let path = std::env::temp_dir().join(format!("alp-faces-inbox-{}", std::process::id()));
        std::fs::write(&path, "answer 9 y").unwrap();
        let p = Pending::Delete(4, true);
        append(&path, &p).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(Pending::decode_all(&text), [p]);
    }

    #[test]
    fn a_waiting_merge_shows_one_person() {
        let mut k = Knowledge::default();
        let dana = k.new_person("Dana");
        let other = k.new_person("Dana B");
        let qs = vec![Question {
            faces: vec![2],
            person: other,
            similarity: 0.4,
        }];
        let mut r = review(&k, &Map::default(), &photos(), &qs);
        hide_pending(&mut r, &[Pending::Merge(other, dana)]);
        assert_eq!(r.people.iter().map(|p| p.id).collect::<Vec<_>>(), [dana]);
        assert_eq!(
            (r.questions[0].person, r.questions[0].name.as_str()),
            (dana, "Dana")
        );
        // The other one is gone: nobody disappears.
        hide_pending(&mut r, &[Pending::Merge(dana, other)]);
        assert_eq!(r.people.len(), 1);
        // Answered before the page was read again: it still named the other.
        let mut r = review(&k, &Map::default(), &photos(), &qs);
        let answer = Pending::Answer(2, Answer::Yes, Some(other));
        hide_pending(&mut r, &[Pending::Merge(other, dana), answer]);
        assert!(r.questions.is_empty());
    }

    #[test]
    fn questions_file_round_trips() {
        let qs = vec![
            Question {
                faces: vec![3, 9, 12],
                person: 4,
                similarity: 0.412,
            },
            Question {
                faces: vec![5],
                person: 1,
                similarity: -0.05,
            },
        ];
        let back = decode_questions(&encode_questions(&qs)).unwrap();
        assert_eq!(back, qs);
        assert!(decode_questions("nope\n").is_err());
        assert!(decode_questions(&format!("{HEADER}\nq 1 400\n")).is_err());
        assert!(decode_questions(&format!("{HEADER}\nq 1 400 1,x\n")).is_err());
    }
}
