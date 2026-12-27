// SPDX-License-Identifier: AGPL-3.0-or-later
//! The family layer: who is in which photo, using what the family taught.
//!
//! A family archive has few people, each seen many times. That lets the
//! system help a free model that is weaker than the paid ones on hard
//! faces (side views, small faces):
//!
//! 1. **Reference faces.** Every confirmed face is a candidate reference;
//!    up to [`Settings::max_prototypes`] of the most different ones are
//!    kept per person, so a child at 2 and at 12 can both be recognised.
//! 2. **Good faces lead.** Only faces that pass the quality check can name
//!    a person or start a new group on their own; weak faces (side views,
//!    small, blurry) need a higher match or the help of rule 4.
//! 3. **Once per photo.** A person is never given two faces in one photo.
//! 4. **Bursts.** Faces in photos taken a few seconds apart that look
//!    alike are treated as one: a clear face names the side view next to it.
//! 5. **The family decides.** Confirmations and "this is not X" answers
//!    always win; borderline cases become questions instead of guesses.
//!
//! Embeddings are kept as one signed byte per number ([`quantise`]: a unit
//! vector times 127), a quarter of the memory of 32-bit floats; cosines
//! change by well under 0.01. Similarity is the cosine of two embeddings
//! (-1 to 1). The numbers
//! in [`Settings::default`] are starting values for AuraFace, to be tuned
//! on the comparison test (ADR 0052, open item 1).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

pub type FaceId = u64;
pub type PersonId = u64;
pub type PhotoId = u64;

/// One face as the family layer sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    pub id: FaceId,
    pub photo: PhotoId,
    /// When the photo was taken, in seconds; `None` when unknown.
    pub taken_at: Option<i64>,
    /// Passed the quality check (`detect::Quality::is_good`).
    pub good: bool,
    /// [`quantise`]d unit embedding.
    pub embedding: Vec<i8>,
}

/// A named person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    /// Kept, but not shown in the gallery.
    pub hidden: bool,
}

/// Everything the family taught the system. Saved by [`crate::store`];
/// embeddings are not part of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Knowledge {
    pub people: BTreeMap<PersonId, Person>,
    /// Face confirmed as a person.
    pub confirmed: BTreeMap<FaceId, PersonId>,
    /// "This is not that person."
    pub rejected: BTreeSet<(FaceId, PersonId)>,
    /// "This is not a face" (a statue, a poster): never grouped.
    pub not_faces: BTreeSet<FaceId>,
    pub(crate) next_person: PersonId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnowledgeError {
    NoSuchPerson(PersonId),
    SamePerson,
}

impl fmt::Display for KnowledgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchPerson(p) => write!(f, "no person {p}"),
            Self::SamePerson => write!(f, "cannot merge a person into itself"),
        }
    }
}

impl std::error::Error for KnowledgeError {}

impl Knowledge {
    /// Adds a person and returns the new id (ids are never reused).
    pub fn new_person(&mut self, name: &str) -> PersonId {
        self.next_person = self.next_person.max(1);
        let id = self.next_person;
        self.next_person += 1;
        self.people.insert(
            id,
            Person {
                name: name.to_owned(),
                hidden: false,
            },
        );
        id
    }

    pub fn rename(&mut self, person: PersonId, name: &str) -> Result<(), KnowledgeError> {
        let p = self
            .people
            .get_mut(&person)
            .ok_or(KnowledgeError::NoSuchPerson(person))?;
        name.clone_into(&mut p.name);
        Ok(())
    }

    pub fn set_hidden(&mut self, person: PersonId, hidden: bool) -> Result<(), KnowledgeError> {
        let p = self
            .people
            .get_mut(&person)
            .ok_or(KnowledgeError::NoSuchPerson(person))?;
        p.hidden = hidden;
        Ok(())
    }

    /// "This face is that person."
    pub fn confirm(&mut self, face: FaceId, person: PersonId) -> Result<(), KnowledgeError> {
        if !self.people.contains_key(&person) {
            return Err(KnowledgeError::NoSuchPerson(person));
        }
        self.rejected.remove(&(face, person));
        self.not_faces.remove(&face);
        self.confirmed.insert(face, person);
        Ok(())
    }

    /// "This face is not that person."
    pub fn reject(&mut self, face: FaceId, person: PersonId) {
        if self.confirmed.get(&face) == Some(&person) {
            self.confirmed.remove(&face);
        }
        self.rejected.insert((face, person));
    }

    /// "This is not a face."
    pub fn mark_not_a_face(&mut self, face: FaceId) {
        self.confirmed.remove(&face);
        self.not_faces.insert(face);
    }

    /// Moves everything about `from` to `into` and removes `from`.
    pub fn merge(&mut self, from: PersonId, into: PersonId) -> Result<(), KnowledgeError> {
        if from == into {
            return Err(KnowledgeError::SamePerson);
        }
        for p in [from, into] {
            if !self.people.contains_key(&p) {
                return Err(KnowledgeError::NoSuchPerson(p));
            }
        }
        for v in self.confirmed.values_mut() {
            if *v == from {
                *v = into;
            }
        }
        let moved: Vec<FaceId> = self
            .rejected
            .iter()
            .filter(|(_, p)| *p == from)
            .map(|(f, _)| *f)
            .collect();
        for f in moved {
            self.rejected.remove(&(f, from));
            // A face confirmed as the merged person is no longer "not them".
            if self.confirmed.get(&f) != Some(&into) {
                self.rejected.insert((f, into));
            }
        }
        // One already known to be `into` was said not to be `into`, or the
        // other way round: the confirmation is the later word.
        let confirmed = &self.confirmed;
        self.rejected.retain(|(f, p)| confirmed.get(f) != Some(p));
        self.people.remove(&from);
        Ok(())
    }

    /// Deletes a person and everything the family said about them. Their
    /// faces become unknown faces again; returns how many confirmations
    /// were removed.
    pub fn delete_person(&mut self, person: PersonId) -> Result<usize, KnowledgeError> {
        if self.people.remove(&person).is_none() {
            return Err(KnowledgeError::NoSuchPerson(person));
        }
        let before = self.confirmed.len();
        self.confirmed.retain(|_, p| *p != person);
        self.rejected.retain(|(_, p)| *p != person);
        Ok(before - self.confirmed.len())
    }

    /// Forgets everything (face recognition turned off).
    pub fn forget_everything(&mut self) {
        *self = Self {
            next_person: self.next_person,
            ..Self::default()
        };
    }
}

/// Thresholds of the family layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// A good face this close to a reference face is named.
    pub assign: f32,
    /// A weak face needs this much on its own.
    pub assign_weak: f32,
    /// Between this and `assign` the family is asked.
    pub ask: f32,
    /// Two unknown faces this close may start a new group together.
    pub cluster: f32,
    /// Photos this many seconds apart count as one burst.
    pub burst_seconds: i64,
    /// Faces in a burst this close are treated as one person.
    pub burst_similarity: f32,
    /// Reference faces kept per person.
    pub max_prototypes: usize,
    /// Smallest new group offered to the family.
    pub min_group: usize,
    /// Most questions offered at once.
    pub max_questions: usize,
    /// Most new groups formed in one pass. Unknown faces that match none of
    /// them stay unnamed; this bounds the work on archives full of strangers.
    pub max_new_groups: usize,
    /// Most later faces a face is compared with inside one burst (photos
    /// imported with one shared date would otherwise all be compared).
    pub burst_neighbours: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            assign: 0.50,
            assign_weak: 0.56,
            ask: 0.40,
            cluster: 0.50,
            burst_seconds: 3,
            burst_similarity: 0.35,
            max_prototypes: 8,
            min_group: 3,
            max_questions: 20,
            max_new_groups: 1000,
            burst_neighbours: 50,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The family said so.
    Confirmed,
    /// Close to the person's reference faces.
    Similar,
    /// Named through a clearer face in the same burst.
    Burst,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Assignment {
    pub person: PersonId,
    /// This face's own best match with the person (1 when confirmed).
    pub similarity: f32,
    pub reason: Reason,
}

/// "Is this <person>?" One answer covers every face in `faces` (a burst).
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub faces: Vec<FaceId>,
    pub person: PersonId,
    pub similarity: f32,
}

/// Result of one run of [`organise`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    pub assigned: BTreeMap<FaceId, Assignment>,
    pub questions: Vec<Question>,
    /// New groups of one unknown person each, largest first, for the
    /// family to name.
    pub groups: Vec<Vec<FaceId>>,
    pub unassigned: Vec<FaceId>,
}

/// One byte per number: a unit vector times 127, rounded.
#[must_use]
pub fn quantise(unit: &[f32]) -> Vec<i8> {
    unit.iter()
        .map(|x| (x * 127.0).round().clamp(-127.0, 127.0) as i8)
        .collect()
}

/// Cosine of two quantised unit vectors.
#[must_use]
pub fn dot(a: &[i8], b: &[i8]) -> f32 {
    if a.len() != b.len() {
        return 0.0; // of another model: they say nothing about each other
    }
    let s: i32 = a
        .iter()
        .zip(b)
        .map(|(x, y)| i32::from(*x) * i32::from(*y))
        .sum();
    s as f32 / (127.0 * 127.0)
}

fn dotf(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn unit(sum: &[f32]) -> Vec<f32> {
    let n = dotf(sum, sum).sqrt();
    if n <= f32::EPSILON {
        sum.to_vec()
    } else {
        sum.iter().map(|x| x / n).collect()
    }
}

/// Picks up to `max` reference faces: the first confirmed face, then each
/// time the face least like the ones already picked.
#[must_use]
pub fn prototypes<'a>(confirmed: &[&'a [i8]], max: usize) -> Vec<&'a [i8]> {
    let mut picked: Vec<&[i8]> = Vec::new();
    if max == 0 {
        return picked;
    }
    let Some(first) = confirmed.first() else {
        return picked;
    };
    picked.push(first);
    // Faces already picked count as fully covered.
    let mut closest: Vec<f32> = confirmed.iter().map(|e| dot(e, first)).collect();
    closest[0] = f32::INFINITY;
    while picked.len() < max {
        let Some((i, &c)) = closest.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)) else {
            break;
        };
        if c >= 0.99 {
            break; // everything left is already covered
        }
        picked.push(confirmed[i]);
        for (j, e) in confirmed.iter().enumerate() {
            closest[j] = closest[j].max(dot(e, confirmed[i]));
        }
        closest[i] = f32::INFINITY;
    }
    picked
}

/// How often faces without a place get another turn at new groups.
const GROUP_PASSES: usize = 5;

/// The longest burst, in times [`Settings::burst_seconds`].
const BURST_LONGEST: i64 = 10;

/// Union-find over face indices that refuses to join two faces of one
/// photo or two faces confirmed as different people.
struct Bursts {
    parent: Vec<usize>,
    /// First and last moment of each burst, and how far apart they may be:
    /// a chain of close moments can go on for minutes (audit K012-02).
    span: HashMap<usize, (i64, i64)>,
    longest: i64,
    photos: HashMap<usize, BTreeSet<PhotoId>>,
    people: HashMap<usize, BTreeSet<PersonId>>,
}

impl Bursts {
    fn new(faces: &[&Face], k: &Knowledge, longest: i64) -> Self {
        let mut span = HashMap::new();
        let mut photos = HashMap::new();
        let mut people = HashMap::new();
        for (i, f) in faces.iter().enumerate() {
            photos.insert(i, BTreeSet::from([f.photo]));
            if let Some(t) = f.taken_at {
                span.insert(i, (t, t));
            }
            let mut p = BTreeSet::new();
            if let Some(&c) = k.confirmed.get(&f.id) {
                p.insert(c);
            }
            people.insert(i, p);
        }
        Self {
            parent: (0..faces.len()).collect(),
            span,
            longest,
            photos,
            people,
        }
    }

    fn root(&mut self, mut i: usize) -> usize {
        while self.parent[i] != i {
            self.parent[i] = self.parent[self.parent[i]];
            i = self.parent[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.root(a), self.root(b));
        if ra == rb {
            return;
        }
        let photos_clash = !self.photos[&ra].is_disjoint(&self.photos[&rb]);
        let people: BTreeSet<PersonId> =
            self.people[&ra].union(&self.people[&rb]).copied().collect();
        if photos_clash || people.len() > 1 {
            return;
        }
        let (keep, gone) = if ra < rb { (ra, rb) } else { (rb, ra) };
        if let (Some(&(a0, a1)), Some(&(b0, b1))) = (self.span.get(&ra), self.span.get(&rb)) {
            let both = (a0.min(b0), a1.max(b1));
            if both.1 - both.0 > self.longest {
                return;
            }
            self.span.insert(keep, both);
        }
        self.parent[gone] = keep;
        let moved = self.photos.remove(&gone).unwrap_or_default();
        self.photos.entry(keep).or_default().extend(moved);
        self.people.remove(&gone);
        self.people.insert(keep, people);
    }
}

/// Decides who is in which photo. Pure: the same input always gives the
/// same outcome, and nothing is saved.
#[must_use]
pub fn organise(faces: &[Face], k: &Knowledge, s: &Settings) -> Outcome {
    let all: Vec<&Face> = faces
        .iter()
        .filter(|f| !k.not_faces.contains(&f.id))
        .collect();
    // A face without numbers can only be who the family says.
    let mut faces: Vec<&Face> = all
        .iter()
        .copied()
        .filter(|f| !f.embedding.is_empty())
        .collect();
    faces.sort_by_key(|f| f.id);
    let mut out = Outcome::default();

    // 1. Reference faces per person.
    let mut confirmed_emb: BTreeMap<PersonId, Vec<&[i8]>> = BTreeMap::new();
    for f in &faces {
        if let Some(p) = k.confirmed.get(&f.id).filter(|p| k.people.contains_key(p)) {
            confirmed_emb.entry(*p).or_default().push(&f.embedding);
        }
    }
    let protos: BTreeMap<PersonId, Vec<&[i8]>> = confirmed_emb
        .iter()
        .map(|(p, e)| (*p, prototypes(e, s.max_prototypes)))
        .collect();

    // 2. Bursts.
    let mut bursts = Bursts::new(&faces, k, s.burst_seconds * BURST_LONGEST);
    let mut by_time: Vec<(i64, usize)> = faces
        .iter()
        .enumerate()
        .filter_map(|(i, f)| f.taken_at.map(|t| (t, i)))
        .collect();
    by_time.sort_unstable();
    for (n, &(t, i)) in by_time.iter().enumerate() {
        for &(t2, j) in by_time[n + 1..].iter().take(s.burst_neighbours) {
            if t2.saturating_sub(t) > s.burst_seconds {
                break;
            }
            if faces[i].photo != faces[j].photo
                && dot(&faces[i].embedding, &faces[j].embedding) >= s.burst_similarity
            {
                bursts.join(i, j);
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..faces.len() {
        let r = bursts.root(i);
        groups.entry(r).or_default().push(i);
    }

    // 3. Confirmed faces.
    let mut taken: BTreeSet<(PhotoId, PersonId)> = BTreeSet::new();
    for f in &all {
        if let Some(&p) = k.confirmed.get(&f.id).filter(|p| k.people.contains_key(p)) {
            out.assigned.insert(
                f.id,
                Assignment {
                    person: p,
                    similarity: 1.0,
                    reason: Reason::Confirmed,
                },
            );
            taken.insert((f.photo, p));
        }
    }

    // 4. Score every burst against every person.
    let weak_penalty = (s.assign_weak - s.assign).max(0.0);
    let own_score = |f: &Face, p: PersonId| -> f32 {
        protos
            .get(&p)
            .map(|ps| {
                ps.iter()
                    .map(|e| dot(e, &f.embedding))
                    .fold(f32::NEG_INFINITY, f32::max)
            })
            .unwrap_or(f32::NEG_INFINITY)
    };
    let effective = |f: &Face, raw: f32| if f.good { raw } else { raw - weak_penalty };
    struct Cand {
        score: f32,
        group: usize,
        person: PersonId,
    }
    let mut cands: Vec<Cand> = Vec::new();
    let mut open: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (&g, members) in &groups {
        let unconfirmed: Vec<usize> = members
            .iter()
            .copied()
            .filter(|&i| !out.assigned.contains_key(&faces[i].id))
            .collect();
        if unconfirmed.is_empty() {
            continue;
        }
        let carried: BTreeSet<PersonId> = members
            .iter()
            .filter_map(|&i| out.assigned.get(&faces[i].id).map(|a| a.person))
            .collect();
        for &p in protos.keys() {
            // The family said who this is: nobody else, also when that person
            // cannot be given to every face here (audit K012-01).
            if !carried.is_empty() && !carried.contains(&p) {
                continue;
            }
            if unconfirmed
                .iter()
                .any(|&i| k.rejected.contains(&(faces[i].id, p)))
            {
                continue;
            }
            let score = if carried.contains(&p) {
                1.0
            } else {
                unconfirmed
                    .iter()
                    .map(|&i| effective(faces[i], own_score(faces[i], p)))
                    .fold(f32::NEG_INFINITY, f32::max)
            };
            if score >= s.ask {
                cands.push(Cand {
                    score,
                    group: g,
                    person: p,
                });
            }
        }
        open.insert(g, unconfirmed);
    }
    cands.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.group.cmp(&b.group))
            .then(a.person.cmp(&b.person))
    });

    let mut asked: BTreeMap<usize, (PersonId, f32)> = BTreeMap::new();
    let mut named: BTreeSet<usize> = BTreeSet::new();
    for c in &cands {
        if named.contains(&c.group) {
            continue;
        }
        let Some(members) = open.get(&c.group) else {
            continue;
        };
        if members
            .iter()
            .any(|&i| taken.contains(&(faces[i].photo, c.person)))
        {
            continue; // once per photo
        }
        if c.score >= s.assign {
            // The faces that show it is this person. The others get the name
            // only when they look like one of them: along a chain of close
            // matches the last can be somebody else (audit K012-02).
            let clear: Vec<usize> = groups[&c.group]
                .iter()
                .copied()
                .filter(|&i| match out.assigned.get(&faces[i].id) {
                    Some(a) => a.person == c.person,
                    None => effective(faces[i], own_score(faces[i], c.person)) >= s.assign,
                })
                .collect();
            let mut other = Vec::new();
            for &i in members {
                let raw = own_score(faces[i], c.person);
                let reason = if effective(faces[i], raw) >= s.assign {
                    Reason::Similar
                } else if clear
                    .iter()
                    .any(|&j| dot(&faces[i].embedding, &faces[j].embedding) >= s.burst_similarity)
                {
                    Reason::Burst
                } else {
                    other.push(i);
                    continue;
                };
                out.assigned.insert(
                    faces[i].id,
                    Assignment {
                        person: c.person,
                        similarity: raw.max(-1.0),
                        reason,
                    },
                );
                taken.insert((faces[i].photo, c.person));
            }
            named.insert(c.group);
            asked.remove(&c.group);
            if other.is_empty() {
                open.remove(&c.group);
            } else {
                open.insert(c.group, other);
            }
        } else {
            asked.entry(c.group).or_insert((c.person, c.score));
        }
    }

    // 5. Questions, most useful first.
    let mut questions: Vec<(usize, Question)> = asked
        .iter()
        .filter_map(|(g, (p, sc))| {
            open.get(g).map(|m| {
                let mut ids: Vec<FaceId> = m.iter().map(|&i| faces[i].id).collect();
                ids.sort_unstable();
                (
                    *g,
                    Question {
                        faces: ids,
                        person: *p,
                        similarity: *sc,
                    },
                )
            })
        })
        .collect();
    questions.sort_by(|a, b| {
        b.1.faces
            .len()
            .cmp(&a.1.faces.len())
            .then(b.1.similarity.total_cmp(&a.1.similarity))
            .then(a.0.cmp(&b.0))
    });
    // Once per photo here too: not two faces of a photo as one person.
    let mut offered: BTreeSet<(PhotoId, PersonId)> = BTreeSet::new();
    for (g, q) in questions {
        if out.questions.len() >= s.max_questions {
            break;
        }
        let Some(members) = open.get(&g) else {
            continue;
        };
        let here: Vec<_> = members
            .iter()
            .map(|&i| (faces[i].photo, q.person))
            .collect();
        if here.iter().any(|x| offered.contains(x)) {
            continue;
        }
        offered.extend(here);
        open.remove(&g);
        out.questions.push(q);
    }

    // 6. New groups from what is left: each burst joins the closest group
    // whose photos it does not share, or starts one if it has a good face.
    struct NewGroup {
        sum: Vec<f32>,
        /// `sum` at unit length, kept up to date.
        centre: Vec<f32>,
        photos: BTreeSet<PhotoId>,
        faces: Vec<FaceId>,
    }
    let mut rest: Vec<(bool, usize, Vec<usize>)> = open
        .into_iter()
        .map(|(g, m)| (m.iter().any(|&i| faces[i].good), g, m))
        .collect();
    rest.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.2.len().cmp(&a.2.len()))
            .then(a.1.cmp(&b.1))
    });
    let mut done: Vec<NewGroup> = Vec::new();
    let mut leftover: Vec<FaceId> = Vec::new();
    // Strangers seen once can take every place: those too few for a group
    // make room, and what found none gets another turn.
    for _ in 0..GROUP_PASSES {
        let places = s.max_new_groups.saturating_sub(done.len());
        let mut made: Vec<NewGroup> = Vec::new();
        let mut later = Vec::new();
        for (has_good, seed, members) in rest {
            let lead: Vec<usize> = if has_good {
                members.iter().copied().filter(|&i| faces[i].good).collect()
            } else {
                members.clone()
            };
            let dim = faces[lead[0]].embedding.len();
            let mut sum = vec![0.0f32; dim];
            for &i in &lead {
                for (s_, x) in sum.iter_mut().zip(&faces[i].embedding) {
                    *s_ += f32::from(*x);
                }
            }
            let v = unit(&sum);
            let photos: BTreeSet<PhotoId> = members.iter().map(|&i| faces[i].photo).collect();
            let need = if has_good {
                s.cluster
            } else {
                s.cluster + weak_penalty
            };
            let best = made
                .iter()
                .enumerate()
                .map(|(n, g)| (n, dotf(&g.centre, &v)))
                .filter(|(n, sim)| *sim >= need && made[*n].photos.is_disjoint(&photos))
                .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
            let ids: Vec<FaceId> = members.iter().map(|&i| faces[i].id).collect();
            match best {
                Some((n, _)) => {
                    let g = &mut made[n];
                    for (s_, x) in g.sum.iter_mut().zip(&sum) {
                        *s_ += x;
                    }
                    g.centre = unit(&g.sum);
                    g.photos.extend(photos);
                    g.faces.extend(ids);
                }
                None if has_good && made.len() < places => made.push(NewGroup {
                    centre: v,
                    sum,
                    photos,
                    faces: ids,
                }),
                None => later.push((has_good, seed, members)),
            }
        }
        for g in made {
            if g.faces.len() >= s.min_group {
                done.push(g);
            } else {
                leftover.extend(g.faces);
            }
        }
        rest = later;
        if !rest.iter().any(|(good, ..)| *good) {
            break;
        }
    }
    leftover.extend(
        rest.iter()
            .flat_map(|(_, _, m)| m.iter().map(|&i| faces[i].id)),
    );
    for mut g in done {
        g.faces.sort_unstable();
        out.groups.push(g.faces);
    }
    out.groups
        .sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));
    leftover.sort_unstable();
    out.unassigned = leftover;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rng, noisy};

    #[test]
    fn after_a_merge_nobody_is_both_known_and_refused() {
        for (from, into) in [(0, 1), (1, 0)] {
            let mut k = Knowledge::default();
            let ids = [k.new_person("Dana"), k.new_person("Dana again")];
            k.confirm(5, ids[0]).unwrap();
            k.reject(5, ids[1]);
            k.merge(ids[from], ids[into]).unwrap();
            assert_eq!(k.confirmed.get(&5), Some(&ids[into]));
            assert!(k.rejected.is_empty());
        }
    }

    #[test]
    fn strangers_seen_once_do_not_keep_a_person_out() {
        let mut r = Rng::new(3);
        let one = |n: usize| {
            let mut v = vec![0.0; 128];
            v[n] = 1.0;
            v
        };
        let mut faces: Vec<Face> = (0..10)
            .map(|n| face(n, n, None, true, one(n as usize)))
            .collect();
        let who = one(100);
        for n in 10..13 {
            let mut e = who.clone();
            e[101] = 0.01 * r.unit()[0];
            faces.push(face(n, n, None, true, e));
        }
        let s = Settings {
            max_new_groups: 4,
            ..Settings::default()
        };
        let o = organise(&faces, &Knowledge::default(), &s);
        assert_eq!(o.groups, vec![vec![10, 11, 12]]);
        assert_eq!(o.unassigned.len(), 10);
    }

    fn face(id: FaceId, photo: PhotoId, t: Option<i64>, good: bool, e: Vec<f32>) -> Face {
        Face {
            id,
            photo,
            taken_at: t,
            good,
            embedding: quantise(&e),
        }
    }

    /// Three confirmed faces of Dana and the people's base vectors.
    fn family() -> (Rng, Vec<f32>, Vec<f32>, Vec<Face>, Knowledge, PersonId) {
        let mut r = Rng::new(7);
        let dana = r.unit();
        let other = r.unit();
        let mut k = Knowledge::default();
        let d = k.new_person("Dana");
        let mut faces = Vec::new();
        for n in 0..3 {
            faces.push(face(n, 100 + n, None, true, noisy(&mut r, &dana, 0.6)));
            k.confirm(n, d).unwrap();
        }
        (r, dana, other, faces, k, d)
    }

    #[test]
    fn names_a_new_photo_of_a_known_person() {
        let (mut r, dana, other, mut faces, k, d) = family();
        faces.push(face(10, 200, None, true, noisy(&mut r, &dana, 0.6)));
        faces.push(face(11, 201, None, true, noisy(&mut r, &other, 0.6)));
        let out = organise(&faces, &k, &Settings::default());
        assert_eq!(out.assigned[&0].reason, Reason::Confirmed);
        assert_eq!(out.assigned[&10].person, d);
        assert_eq!(out.assigned[&10].reason, Reason::Similar);
        assert!(!out.assigned.contains_key(&11));
        assert!(out.unassigned.contains(&11));
    }

    #[test]
    fn a_person_appears_once_per_photo() {
        let (mut r, dana, _, mut faces, k, d) = family();
        faces.push(face(10, 300, None, true, noisy(&mut r, &dana, 0.5)));
        faces.push(face(11, 300, None, true, noisy(&mut r, &dana, 0.6)));
        let out = organise(&faces, &k, &Settings::default());
        let named: Vec<_> = [10, 11]
            .iter()
            .filter(|f| out.assigned.get(f).map(|a| a.person) == Some(d))
            .collect();
        assert_eq!(named.len(), 1);
    }

    #[test]
    fn a_clear_face_names_the_side_view_in_the_same_burst() {
        let (mut r, dana, _, mut faces, k, d) = family();
        faces.push(face(10, 400, Some(1000), true, noisy(&mut r, &dana, 0.6)));
        // Weak and far: alone it would not be named.
        let side = noisy(&mut r, &dana, 1.6);
        faces.push(face(11, 401, Some(1002), false, side.clone()));
        let out = organise(&faces, &k, &Settings::default());
        assert_eq!(out.assigned[&11].person, d);
        assert_eq!(out.assigned[&11].reason, Reason::Burst);
        // Without the burst it stays unnamed.
        faces[4].taken_at = Some(9000);
        let out = organise(&faces, &k, &Settings::default());
        assert!(!out.assigned.contains_key(&11));
    }

    #[test]
    fn this_is_not_her_is_respected() {
        let (mut r, dana, _, mut faces, mut k, d) = family();
        faces.push(face(10, 500, None, true, noisy(&mut r, &dana, 0.6)));
        k.reject(10, d);
        let out = organise(&faces, &k, &Settings::default());
        assert!(!out.assigned.contains_key(&10));
        assert!(out.questions.iter().all(|q| !q.faces.contains(&10)));
    }

    #[test]
    fn borderline_faces_become_questions() {
        let (mut r, dana, _, mut faces, k, d) = family();
        let s = Settings::default();
        // Find a sample between `ask` and `assign` against the references.
        let refs: Vec<Vec<i8>> = faces.iter().map(|f| f.embedding.clone()).collect();
        let e = (0..500)
            .map(|_| noisy(&mut r, &dana, 1.6))
            .find(|e| {
                let best = refs
                    .iter()
                    .map(|x| dot(x, &quantise(e)))
                    .fold(f32::MIN, f32::max);
                best > s.ask + 0.01 && best < s.assign - 0.01
            })
            .unwrap();
        faces.push(face(10, 600, None, true, e));
        let out = organise(&faces, &k, &s);
        assert!(!out.assigned.contains_key(&10));
        assert_eq!(out.questions.len(), 1);
        assert_eq!(out.questions[0].person, d);
        assert_eq!(out.questions[0].faces, vec![10]);
    }

    #[test]
    fn unknown_people_become_groups_to_name() {
        let mut r = Rng::new(11);
        let (c, dd) = (r.unit(), r.unit());
        let mut faces = Vec::new();
        for n in 0..5 {
            faces.push(face(n, n, None, true, noisy(&mut r, &c, 0.6)));
        }
        // Two more of C in one photo: they may not both join the group.
        faces.push(face(20, 50, None, true, noisy(&mut r, &c, 0.6)));
        faces.push(face(21, 50, None, true, noisy(&mut r, &c, 0.6)));
        // Two of D: below the smallest group size.
        faces.push(face(30, 60, None, true, noisy(&mut r, &dd, 0.6)));
        faces.push(face(31, 61, None, true, noisy(&mut r, &dd, 0.6)));
        let out = organise(&faces, &Knowledge::default(), &Settings::default());
        assert_eq!(out.groups.len(), 1);
        let g = &out.groups[0];
        assert!(g.len() >= 5);
        assert!(!(g.contains(&20) && g.contains(&21)));
        assert!(out.unassigned.contains(&30) && out.unassigned.contains(&31));
        // Every face is in exactly one place.
        let mut all: Vec<FaceId> = g.iter().chain(&out.unassigned).copied().collect();
        all.sort_unstable();
        let mut each: Vec<FaceId> = faces.iter().map(|f| f.id).collect();
        each.sort_unstable();
        assert_eq!(all, each);
    }

    #[test]
    fn deleting_a_person_forgets_what_the_family_said() {
        let (mut r, dana, _, mut faces, mut k, d) = family();
        faces.push(face(10, 700, None, true, noisy(&mut r, &dana, 0.6)));
        k.reject(10, d);
        assert_eq!(k.delete_person(d).unwrap(), 3);
        assert!(k.confirmed.is_empty() && k.rejected.is_empty() && k.people.is_empty());
        let out = organise(&faces, &k, &Settings::default());
        assert!(out.assigned.is_empty());
        assert_eq!(k.delete_person(d), Err(KnowledgeError::NoSuchPerson(d)));
        // Ids are not reused.
        assert_ne!(k.new_person("Someone"), d);
    }

    #[test]
    fn merging_moves_confirmations_and_rejections() {
        let mut k = Knowledge::default();
        let a = k.new_person("Grandma");
        let b = k.new_person("Savta");
        k.confirm(1, a).unwrap();
        k.confirm(2, b).unwrap();
        k.reject(3, b);
        k.merge(b, a).unwrap();
        assert_eq!(k.confirmed[&2], a);
        assert!(k.rejected.contains(&(3, a)));
        assert!(!k.people.contains_key(&b));
        assert_eq!(k.merge(a, a), Err(KnowledgeError::SamePerson));
    }

    #[test]
    fn not_a_face_is_left_out() {
        let (mut r, dana, _, mut faces, mut k, _) = family();
        faces.push(face(10, 800, None, true, noisy(&mut r, &dana, 0.6)));
        k.mark_not_a_face(10);
        let out = organise(&faces, &k, &Settings::default());
        assert!(!out.assigned.contains_key(&10) && !out.unassigned.contains(&10));
    }

    #[test]
    fn reference_faces_cover_different_looks() {
        let mut r = Rng::new(3);
        let young = r.unit();
        let old = r.unit();
        let mut embs: Vec<Vec<i8>> = (0..6)
            .map(|_| quantise(&noisy(&mut r, &young, 0.3)))
            .collect();
        embs.push(quantise(&noisy(&mut r, &old, 0.3)));
        let refs: Vec<&[i8]> = embs.iter().map(Vec::as_slice).collect();
        let picked = prototypes(&refs, 2);
        assert_eq!(picked.len(), 2);
        assert!(
            std::ptr::eq(picked[1], refs[6]),
            "the different look is kept"
        );
        assert!(prototypes(&refs, 0).is_empty());
        assert_eq!(prototypes(&refs, 100).len(), 7);
    }

    #[test]
    fn one_byte_per_number_keeps_cosines() {
        let mut r = Rng::new(17);
        for _ in 0..20 {
            let a = r.unit();
            let b = noisy(&mut r, &a, 0.8);
            let exact = dotf(&a, &b);
            assert!((dot(&quantise(&a), &quantise(&b)) - exact).abs() < 0.01);
        }
    }

    #[test]
    fn turning_off_forgets_everything() {
        let (_, _, _, _, mut k, d) = family();
        k.forget_everything();
        assert!(k.people.is_empty() && k.confirmed.is_empty());
        assert_ne!(k.new_person("New"), d);
    }
}
