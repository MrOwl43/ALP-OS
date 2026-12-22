// SPDX-License-Identifier: AGPL-3.0-or-later
//! Keeping the photo service's People in step with the family layer
//! (ADR 0052, decision 7).
//!
//! Immich's own machine learning stays off (ADR 0015). ALP-OS finds and
//! names the faces itself and writes the result through Immich's public
//! API (v3.3.3): people (`/people`) and faces drawn by hand (`POST /faces`,
//! which takes a box and a person, no embedding). Nothing in Immich is
//! changed, so the route survives Immich updates as long as these public
//! endpoints do. Immich's web gallery shows People whenever people exist
//! (explore page, `hasPeople`), so its face recognition switch stays off.
//!
//! What the family does in the Immich app is read back as their answers:
//! a renamed person is renamed, a deleted person is deleted, a face moved
//! to another person is a confirmation, a removed face is "not a face", and
//! naming a suggested group confirms the whole group. ALP only ever
//! changes or deletes people and faces it created itself ([`Map`]).

use crate::family::{self, FaceId, Knowledge, Outcome, PersonId};
use crate::model::Observation;
use crate::photos::{Photo, Photos, StoredFace};
use crate::store::StoreError;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// A person in Immich.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePerson {
    pub id: String,
    pub name: String,
}

/// A face in Immich, box corners in pixels of the image it was drawn on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFace {
    pub id: String,
    pub person: Option<String>,
    pub x1: i64,
    pub y1: i64,
    pub x2: i64,
    pub y2: i64,
}

/// A photo in Immich.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteAsset {
    pub id: String,
    /// The service's checksum of the original file.
    pub checksum: String,
    pub taken_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError(pub String);

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "photo service: {}", self.0)
    }
}

impl std::error::Error for ApiError {}

/// The parts of Immich's public API this module uses. [`Http`] is the real
/// one (feature `onnx`); tests use an in-memory fake.
pub trait Api {
    fn people(&mut self) -> Result<Vec<RemotePerson>, ApiError>;
    fn create_person(&mut self, name: &str) -> Result<String, ApiError>;
    fn delete_person(&mut self, id: &str) -> Result<(), ApiError>;
    fn faces(&mut self, asset: &str) -> Result<Vec<RemoteFace>, ApiError>;
    /// `bbox` is x, y, width, height in pixels of an image of `size`.
    fn create_face(
        &mut self,
        asset: &str,
        person: &str,
        size: (u32, u32),
        bbox: [i64; 4],
    ) -> Result<(), ApiError>;
    fn reassign_face(&mut self, face: &str, person: &str) -> Result<(), ApiError>;
    fn delete_face(&mut self, face: &str) -> Result<(), ApiError>;
    /// One page of photos, newest first, and the next page if there is one.
    fn assets(&mut self, page: u32) -> Result<(Vec<RemoteAsset>, Option<u32>), ApiError>;
    /// The photo's preview as JPEG bytes.
    fn preview(&mut self, asset: &str) -> Result<Vec<u8>, ApiError>;
    /// How many photos show this person (a cheap way to see that the family
    /// changed something about them).
    fn person_asset_count(&mut self, id: &str) -> Result<usize, ApiError>;
    /// Gives a person a new name (`PUT /people/{id}`).
    fn rename_person(&mut self, id: &str, name: &str) -> Result<(), ApiError>;
}

/// Which Immich people and faces ALP created. Saved next to the knowledge
/// file (`immich.txt`), in the encrypted index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Map {
    /// Named person -> Immich person.
    pub people: BTreeMap<PersonId, String>,
    /// Unnamed suggested group in Immich -> its faces.
    pub groups: BTreeMap<String, BTreeSet<FaceId>>,
    /// Face -> (Immich face, Immich person it was given).
    pub faces: BTreeMap<FaceId, (String, String)>,
    /// Faces the family moved to a person of their own (or to nobody) in the
    /// app: theirs from then on, never drawn again by ALP.
    pub released: BTreeSet<FaceId>,
    /// Photo count of each ALP-made Immich person after ALP's last write.
    pub counts: BTreeMap<String, usize>,
}

/// Where the map lives on the box (inside the encrypted index).
pub const MAP_PATH: &str = "/var/lib/alp-index/alp/faces/immich.txt";

const MAP_HEADER: &str = "alp-faces-immich 1";

/// A safe Immich id: a UUID (it goes into request paths).
#[must_use]
pub fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

impl Map {
    #[must_use]
    pub fn encode(&self) -> String {
        let mut s = format!("{MAP_HEADER}\n");
        for (p, r) in &self.people {
            s.push_str(&format!("person {p} {r}\n"));
        }
        for (r, faces) in &self.groups {
            let list: Vec<String> = faces.iter().map(u64::to_string).collect();
            s.push_str(&format!("group {r} {}\n", list.join(",")));
        }
        for (f, (rf, rp)) in &self.faces {
            s.push_str(&format!("face {f} {rf} {rp}\n"));
        }
        for (r, n) in &self.counts {
            s.push_str(&format!("count {r} {n}\n"));
        }
        for f in &self.released {
            s.push_str(&format!("released {f}\n"));
        }
        s
    }

    pub fn decode(text: &str) -> Result<Self, StoreError> {
        let bad = |line, reason| StoreError::Format { line, reason };
        let mut lines = text.lines().enumerate();
        if lines.next().map(|(_, l)| l) != Some(MAP_HEADER) {
            return Err(bad(1, "not a version-1 photo service map"));
        }
        let mut m = Self::default();
        for (n, line) in lines {
            let n = n + 1;
            let p: Vec<&str> = line.split(' ').collect();
            let num = |s: &str| s.parse::<u64>().map_err(|_| bad(n, "bad number"));
            let id = |s: &str| {
                if is_uuid(s) {
                    Ok(s.to_owned())
                } else {
                    Err(bad(n, "bad id"))
                }
            };
            match p.as_slice() {
                ["person", a, b] => {
                    m.people.insert(num(a)?, id(b)?);
                }
                ["group", a, list] => {
                    let faces = list
                        .split(',')
                        .filter(|x| !x.is_empty())
                        .map(num)
                        .collect::<Result<_, _>>()?;
                    m.groups.insert(id(a)?, faces);
                }
                ["group", a] => {
                    m.groups.insert(id(a)?, BTreeSet::new());
                }
                ["face", a, b, c] => {
                    m.faces.insert(num(a)?, (id(b)?, id(c)?));
                }
                ["count", a, b] => {
                    m.counts.insert(id(a)?, num(b)? as usize);
                }
                ["released", a] => {
                    m.released.insert(num(a)?);
                }
                [""] => {}
                _ => return Err(bad(n, "unknown record")),
            }
        }
        Ok(m)
    }

    fn alp_person_of(&self, remote: &str) -> Option<PersonId> {
        self.people
            .iter()
            .find(|(_, r)| *r == remote)
            .map(|(p, _)| *p)
    }
}

/// What one run did, for the log.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    /// Photos the service has (when the whole list was read).
    pub photos_total: usize,
    /// Photos still waiting to be analysed after this run.
    pub photos_waiting: usize,
    /// Whether this run decided who is who and wrote it to Immich.
    pub organised: bool,
    /// Photos analysed before this run and still unchanged.
    pub photos_done: usize,
    pub analysed: usize,
    pub unreadable: usize,
    pub family_changes: usize,
    pub created_faces: usize,
    pub moved_faces: usize,
    pub deleted_faces: usize,
    /// "Is this <person>?" questions of this run, when it organised.
    pub questions: Vec<family::Question>,
}

/// Turns a preview into faces: (width, height, faces).
pub type Analyse<'a> = dyn FnMut(&[u8]) -> Result<(u32, u32, Vec<Observation>), String> + 'a;

/// Step 1: reads what the family changed in the Immich app since the last run.
/// Only people whose photo count changed since ALP's last write are looked
/// at photo by photo, unless `full` (once a day).
pub fn pull(
    api: &mut dyn Api,
    map: &mut Map,
    k: &mut Knowledge,
    photos: &Photos,
    full: bool,
    r: &mut Report,
) -> Result<(), ApiError> {
    let remote: BTreeMap<String, String> =
        api.people()?.into_iter().map(|p| (p.id, p.name)).collect();
    let mut orphans: Vec<FaceId> = Vec::new();
    for (p, rid) in map.people.clone() {
        match remote.get(&rid) {
            None => {
                // Deleted in the app: forget the person and what was said about them.
                let _ = k.delete_person(p);
                map.people.remove(&p);
                orphans.extend(
                    map.faces
                        .iter()
                        .filter(|(_, (_, rp))| *rp == rid)
                        .map(|(f, _)| *f),
                );
                r.family_changes += 1;
            }
            Some(name) if !name.is_empty() && k.people.get(&p).is_some_and(|x| x.name != *name) => {
                let _ = k.rename(p, name);
                r.family_changes += 1;
            }
            Some(_) => {}
        }
    }
    for (rid, faces) in map.groups.clone() {
        match remote.get(&rid) {
            None => {
                map.groups.remove(&rid);
                orphans.extend(
                    map.faces
                        .iter()
                        .filter(|(_, (_, rp))| *rp == rid)
                        .map(|(f, _)| *f),
                );
                r.family_changes += 1;
            }
            Some(name) if !name.is_empty() => {
                // Naming a suggested group confirms all of it.
                let p = k.new_person(name);
                for f in &faces {
                    let _ = k.confirm(*f, p);
                }
                map.groups.remove(&rid);
                map.people.insert(p, rid);
                r.family_changes += 1;
            }
            Some(_) => {}
        }
    }
    // ALP's faces of a person or group the family deleted are ALP's to clean up.
    for f in orphans {
        if let Some((rf, _)) = map.faces.remove(&f) {
            api.delete_face(&rf)?;
        }
    }

    // Faces moved or removed in the app, for the people whose count moved.
    let mut changed: BTreeSet<String> = BTreeSet::new();
    for rid in map
        .people
        .values()
        .chain(map.groups.keys())
        .cloned()
        .collect::<Vec<_>>()
    {
        let n = api.person_asset_count(&rid)?;
        if full || map.counts.get(&rid) != Some(&n) {
            changed.insert(rid);
        }
    }
    let asset_of = photos.asset_of_faces();
    let mut by_asset: BTreeMap<String, Vec<FaceId>> = BTreeMap::new();
    for (f, (_, rp)) in &map.faces {
        if !changed.contains(rp) {
            continue;
        }
        if let Some(asset) = asset_of.get(f) {
            by_asset.entry((*asset).to_owned()).or_default().push(*f);
        }
    }
    for (asset, faces) in by_asset {
        let now: BTreeMap<String, Option<String>> = api
            .faces(&asset)?
            .into_iter()
            .map(|x| (x.id, x.person))
            .collect();
        for f in faces {
            let Some((rf, rp)) = map.faces.get(&f).cloned() else {
                continue;
            };
            let old = map.alp_person_of(&rp);
            match now.get(&rf) {
                None => {
                    k.mark_not_a_face(f);
                    map.faces.remove(&f);
                    r.family_changes += 1;
                }
                Some(np) if np.as_deref() != Some(rp.as_str()) => {
                    if let Some(o) = old {
                        k.reject(f, o);
                    }
                    for g in map.groups.values_mut() {
                        g.remove(&f);
                    }
                    let np = np.clone().unwrap_or_default();
                    if let Some(p) = map.alp_person_of(&np) {
                        let _ = k.confirm(f, p);
                        map.faces.insert(f, (rf, np));
                    } else if let Some(g) = map.groups.get_mut(&np) {
                        g.insert(f);
                        map.faces.insert(f, (rf, np));
                    } else {
                        // Their own person, or nobody: the face is theirs now.
                        map.faces.remove(&f);
                        map.released.insert(f);
                    }
                    r.family_changes += 1;
                }
                Some(_) => {}
            }
        }
    }
    Ok(())
}

/// Photos analysed between two saves of the photos file, so a restart or a
/// power cut loses at most this much work.
pub const CHECKPOINT_EVERY: usize = 25;

/// How much one run may do.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Most photos analysed in one run.
    pub photos: usize,
    /// No new photo is started after this moment.
    pub until: Option<std::time::Instant>,
}

impl Limits {
    fn reached(&self, r: &Report) -> bool {
        r.analysed >= self.photos || self.until.is_some_and(|t| std::time::Instant::now() >= t)
    }
}

/// Step 2: finds faces in photos not analysed yet or changed since, newest
/// first, within `limits`; `checkpoint` saves progress every
/// [`CHECKPOINT_EVERY`] photos. Photos the service no longer lists are
/// forgotten (once the whole list has been read).
pub fn analyse_new(
    api: &mut dyn Api,
    analyse: &mut Analyse<'_>,
    photos: &mut Photos,
    limits: Limits,
    checkpoint: &mut dyn FnMut(&mut Photos),
    r: &mut Report,
) -> Result<(), ApiError> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut page = Some(1);
    while let Some(n) = page {
        let (assets, next) = api.assets(n)?;
        for a in assets {
            if !is_uuid(&a.id) {
                continue;
            }
            seen.insert(a.id.clone());
            if photos.get(&a.id).is_some_and(|p| p.checksum == a.checksum) {
                r.photos_done += 1;
                continue;
            }
            if limits.reached(r) {
                r.photos_waiting += 1;
                continue;
            }
            let bytes = api.preview(&a.id)?;
            let (width, height, obs) = match analyse(&bytes) {
                Ok(x) => x,
                Err(_) => {
                    // Kept as analysed with no faces, so it is not tried on every run.
                    r.unreadable += 1;
                    (0, 0, Vec::new())
                }
            };
            let faces = obs
                .into_iter()
                .map(|o| StoredFace {
                    id: photos.new_face_id(),
                    x: o.detection.x,
                    y: o.detection.y,
                    w: o.detection.w,
                    h: o.detection.h,
                    score: o.detection.score,
                    turn: o.quality.turn,
                    good: o.good,
                    embedding: family::quantise(&o.embedding),
                })
                .collect();
            photos.put(
                &a.id,
                Photo {
                    checksum: a.checksum,
                    taken_at: a.taken_at,
                    width,
                    height,
                    faces,
                },
            );
            r.analysed += 1;
            if r.analysed.is_multiple_of(CHECKPOINT_EVERY) {
                checkpoint(photos);
            }
        }
        page = next;
    }
    r.photos_total = seen.len();
    photos.keep_only(&|a| seen.contains(a));
    Ok(())
}

fn locate<'a>(
    photos: &'a Photos,
    asset_of: &BTreeMap<FaceId, &'a str>,
    face: FaceId,
) -> Option<(&'a str, &'a Photo, &'a StoredFace)> {
    let asset = *asset_of.get(&face)?;
    let photo = photos.get(asset)?;
    let f = photo.faces.iter().find(|x| x.id == face)?;
    Some((asset, photo, f))
}

fn bbox(f: &StoredFace, p: &Photo) -> [i64; 4] {
    let clamp = |v: f32, max: u32| (v.round() as i64).clamp(0, i64::from(max));
    let x = clamp(f.x, p.width);
    let y = clamp(f.y, p.height);
    let w = (clamp(f.x + f.w, p.width) - x).max(1);
    let h = (clamp(f.y + f.h, p.height) - y).max(1);
    [x, y, w, h]
}

/// Step 3: writes the outcome to Immich: named people, suggested groups (as
/// unnamed people) and their faces. Hidden people are kept but not shown.
pub fn push(
    api: &mut dyn Api,
    map: &mut Map,
    k: &Knowledge,
    photos: &Photos,
    out: &Outcome,
    r: &mut Report,
) -> Result<(), ApiError> {
    let asset_of = photos.asset_of_faces();
    let mut want: BTreeMap<FaceId, String> = BTreeMap::new();

    // Named people.
    for (face, a) in &out.assigned {
        if map.released.contains(face) {
            continue;
        }
        let Some(person) = k.people.get(&a.person) else {
            continue;
        };
        if person.hidden {
            continue;
        }
        let rid = match map.people.get(&a.person) {
            Some(r) => r.clone(),
            None => {
                let r = api.create_person(&person.name)?;
                map.people.insert(a.person, r.clone());
                r
            }
        };
        want.insert(*face, rid);
    }

    // Suggested groups keep their Immich person while they overlap.
    let mut kept: BTreeSet<String> = BTreeSet::new();
    for g in &out.groups {
        let faces: BTreeSet<FaceId> = g.iter().copied().collect();
        let reuse = map
            .groups
            .iter()
            .filter(|(rid, old)| !kept.contains(*rid) && !old.is_disjoint(&faces))
            .max_by_key(|(_, old)| old.intersection(&faces).count())
            .map(|(rid, _)| rid.clone());
        let rid = match reuse {
            Some(r) => r,
            None => api.create_person("")?,
        };
        kept.insert(rid.clone());
        for f in faces.iter().filter(|f| !map.released.contains(f)) {
            want.insert(*f, rid.clone());
        }
        map.groups.insert(rid, faces);
    }

    // Faces no longer wanted where they are.
    for (f, (rf, _)) in map.faces.clone() {
        if !want.contains_key(&f) {
            api.delete_face(&rf)?;
            map.faces.remove(&f);
            r.deleted_faces += 1;
        }
    }
    // Groups that no longer form: their (now empty) Immich person goes.
    for rid in map.groups.keys().cloned().collect::<Vec<_>>() {
        if !kept.contains(&rid) {
            api.delete_person(&rid)?;
            map.groups.remove(&rid);
        }
    }

    // Move or create.
    let mut new_on: BTreeMap<String, Vec<FaceId>> = BTreeMap::new();
    for (f, rid) in &want {
        match map.faces.get(f) {
            Some((_, rp)) if rp == rid => {}
            Some((rf, _)) => {
                api.reassign_face(rf, rid)?;
                let rf = rf.clone();
                map.faces.insert(*f, (rf, rid.clone()));
                r.moved_faces += 1;
            }
            None => {
                let Some((asset, photo, face)) = locate(photos, &asset_of, *f) else {
                    continue;
                };
                api.create_face(asset, rid, (photo.width, photo.height), bbox(face, photo))?;
                new_on.entry(asset.to_owned()).or_default().push(*f);
                r.created_faces += 1;
            }
        }
    }
    // POST /faces returns nothing: find the new faces by their boxes.
    for (asset, faces) in new_on {
        let known: BTreeSet<String> = map.faces.values().map(|(rf, _)| rf.clone()).collect();
        let remote: Vec<RemoteFace> = api
            .faces(&asset)?
            .into_iter()
            .filter(|x| !known.contains(&x.id))
            .collect();
        for f in faces {
            let Some((_, photo, face)) = locate(photos, &asset_of, f) else {
                continue;
            };
            let [x, y, w, h] = bbox(face, photo);
            let rid = &want[&f];
            if let Some(m) = remote.iter().find(|m| {
                m.person.as_deref() == Some(rid.as_str())
                    && m.x1 == x
                    && m.y1 == y
                    && m.x2 == x + w
                    && m.y2 == y + h
            }) {
                map.faces.insert(f, (m.id.clone(), rid.clone()));
            }
        }
    }
    // Remember the counts after ALP's own writes, so the next run only looks
    // at people the family changed.
    map.counts.clear();
    for rid in map
        .people
        .values()
        .chain(map.groups.keys())
        .cloned()
        .collect::<Vec<_>>()
    {
        let n = api.person_asset_count(&rid)?;
        map.counts.insert(rid, n);
    }
    Ok(())
}

/// One run: read the family's changes, analyse new photos within
/// `limits`, and decide and write back when the run caught up with the
/// archive, when the family changed something, or when `full` (once a day;
/// it also re-reads every person's photos). While a large archive is still
/// being worked through, runs only analyse, so deciding who is who does not
/// repeat over every face on every run. `organise_now` decides and writes
/// back as well (the family answered on the screen since the last run).
#[allow(clippy::too_many_arguments)]
pub fn sync_once(
    api: &mut dyn Api,
    analyse: &mut Analyse<'_>,
    map: &mut Map,
    k: &mut Knowledge,
    photos: &mut Photos,
    settings: &family::Settings,
    limits: Limits,
    full: bool,
    organise_now: bool,
    checkpoint: &mut dyn FnMut(&mut Photos),
) -> Result<Report, ApiError> {
    let mut r = Report::default();
    pull(api, map, k, photos, full, &mut r)?;
    analyse_new(api, analyse, photos, limits, checkpoint, &mut r)?;
    if r.photos_waiting == 0 || r.family_changes > 0 || full || organise_now {
        let faces = photos.faces();
        let out = family::organise(&faces, k, settings);
        drop(faces);
        push(api, map, k, photos, &out, &mut r)?;
        r.questions = out.questions;
        r.organised = true;
    }
    Ok(r)
}

/// Deletes a person everywhere: in Immich, in what the family taught, and
/// the faces ALP drew for them. With `forget_faces`, their faces are also
/// removed from the photos file (they will not be suggested again).
pub fn delete_person(
    api: &mut dyn Api,
    map: &mut Map,
    k: &mut Knowledge,
    photos: &mut Photos,
    person: PersonId,
    forget_faces: bool,
) -> Result<(), ApiError> {
    let mine: Vec<FaceId> = k
        .confirmed
        .iter()
        .filter(|(_, p)| **p == person)
        .map(|(f, _)| *f)
        .collect();
    if let Some(rid) = map.people.get(&person).cloned() {
        for (f, (rf, _)) in map
            .faces
            .clone()
            .into_iter()
            .filter(|(_, (_, rp))| *rp == rid)
        {
            api.delete_face(&rf)?;
            map.faces.remove(&f);
        }
        api.delete_person(&rid)?;
        map.people.remove(&person);
    }
    let _ = k.delete_person(person);
    if forget_faces {
        photos.forget_faces(&mine);
    }
    Ok(())
}

/// Face recognition turned off: removes every person and face ALP created
/// in Immich. The caller then erases the three files.
pub fn remove_everything(api: &mut dyn Api, map: &mut Map) -> Result<(), ApiError> {
    for (f, (rf, _)) in map.faces.clone() {
        api.delete_face(&rf)?;
        map.faces.remove(&f);
    }
    for rid in map
        .people
        .values()
        .chain(map.groups.keys())
        .cloned()
        .collect::<Vec<_>>()
    {
        api.delete_person(&rid)?;
    }
    *map = Map::default();
    Ok(())
}

#[cfg(feature = "onnx")]
pub use http::Http;

#[cfg(feature = "onnx")]
mod http {
    //! Immich's public API over the loopback HTTP client of `alp-live`,
    //! with the family account's key (it owns the photos and people).

    use super::{Api, ApiError, RemoteAsset, RemoteFace, RemotePerson, is_uuid};
    use alp_live::http;
    use serde_json::{Value, json};

    pub struct Http {
        key: String,
    }

    impl Http {
        /// `key` is the family account's API key (`alp_live::immich::family_key`).
        #[must_use]
        pub fn new(key: &str) -> Self {
            Self {
                key: key.to_owned(),
            }
        }

        fn call(
            &self,
            method: &str,
            path: &str,
            body: Option<&Value>,
        ) -> Result<http::Response, ApiError> {
            let b = body.map(|v| v.to_string().into_bytes());
            let r = http::request(
                alp_live::immich::API,
                method,
                &format!("/api{path}"),
                &[format!("x-api-key: {}", self.key)],
                b.as_deref(),
            )
            .map_err(|e| ApiError(format!("{method} {path}: {e}")))?;
            if (200..300).contains(&r.status) {
                Ok(r)
            } else {
                Err(ApiError(format!("{method} {path}: answer {}", r.status)))
            }
        }

        fn json(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, ApiError> {
            let r = self.call(method, path, body)?;
            r.json()
                .ok_or_else(|| ApiError(format!("{method} {path}: not JSON")))
        }
    }

    fn id(v: &Value) -> Result<String, ApiError> {
        v.as_str()
            .filter(|s| is_uuid(s))
            .map(str::to_owned)
            .ok_or_else(|| ApiError("bad id in answer".into()))
    }

    fn need_uuid(s: &str) -> Result<&str, ApiError> {
        if is_uuid(s) {
            Ok(s)
        } else {
            Err(ApiError("refusing a malformed id".into()))
        }
    }

    impl Api for Http {
        fn people(&mut self) -> Result<Vec<RemotePerson>, ApiError> {
            let mut out = Vec::new();
            for page in 1..=1000 {
                let v = self.json(
                    "GET",
                    &format!("/people?withHidden=true&size=500&page={page}"),
                    None,
                )?;
                for p in v["people"].as_array().into_iter().flatten() {
                    out.push(RemotePerson {
                        id: id(&p["id"])?,
                        name: p["name"].as_str().unwrap_or("").to_owned(),
                    });
                }
                if v["hasNextPage"].as_bool() != Some(true) {
                    break;
                }
            }
            Ok(out)
        }

        fn create_person(&mut self, name: &str) -> Result<String, ApiError> {
            let body = if name.is_empty() {
                json!({})
            } else {
                json!({"name": name})
            };
            id(&self.json("POST", "/people", Some(&body))?["id"])
        }

        fn delete_person(&mut self, pid: &str) -> Result<(), ApiError> {
            self.call(
                "DELETE",
                &format!("/people/{}", need_uuid(pid)?),
                Some(&json!({})),
            )
            .map(|_| ())
        }

        fn faces(&mut self, asset: &str) -> Result<Vec<RemoteFace>, ApiError> {
            let v = self.json("GET", &format!("/faces?id={}", need_uuid(asset)?), None)?;
            let mut out = Vec::new();
            for f in v.as_array().into_iter().flatten() {
                let n = |k: &str| f[k].as_i64().unwrap_or(-1);
                out.push(RemoteFace {
                    id: id(&f["id"])?,
                    person: f["person"]["id"]
                        .as_str()
                        .filter(|s| is_uuid(s))
                        .map(str::to_owned),
                    x1: n("boundingBoxX1"),
                    y1: n("boundingBoxY1"),
                    x2: n("boundingBoxX2"),
                    y2: n("boundingBoxY2"),
                });
            }
            Ok(out)
        }

        fn create_face(
            &mut self,
            asset: &str,
            person: &str,
            size: (u32, u32),
            b: [i64; 4],
        ) -> Result<(), ApiError> {
            let body = json!({
                "assetId": need_uuid(asset)?, "personId": need_uuid(person)?,
                "imageWidth": size.0, "imageHeight": size.1,
                "x": b[0], "y": b[1], "width": b[2], "height": b[3],
            });
            self.call("POST", "/faces", Some(&body)).map(|_| ())
        }

        fn reassign_face(&mut self, face: &str, person: &str) -> Result<(), ApiError> {
            // PUT /faces/{person} with the face's id (reassignFacesById, v3.3.3). VERIFY on CI.
            let body = json!({"id": need_uuid(face)?});
            self.call(
                "PUT",
                &format!("/faces/{}", need_uuid(person)?),
                Some(&body),
            )
            .map(|_| ())
        }

        fn delete_face(&mut self, face: &str) -> Result<(), ApiError> {
            self.call(
                "DELETE",
                &format!("/faces/{}", need_uuid(face)?),
                Some(&json!({"force": true})),
            )
            .map(|_| ())
        }

        fn assets(&mut self, page: u32) -> Result<(Vec<RemoteAsset>, Option<u32>), ApiError> {
            let body = json!({"page": page, "size": 500, "type": "IMAGE", "order": "desc"});
            let v = self.json("POST", "/search/metadata", Some(&body))?;
            let mut out = Vec::new();
            for a in v["assets"]["items"].as_array().into_iter().flatten() {
                let Ok(aid) = id(&a["id"]) else { continue };
                out.push(RemoteAsset {
                    id: aid,
                    checksum: a["checksum"]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .filter(|c| !c.is_whitespace())
                        .take(128)
                        .collect(),
                    taken_at: a["fileCreatedAt"].as_str().and_then(super::unix_of_iso),
                });
            }
            let next = v["assets"]["nextPage"]
                .as_str()
                .and_then(|s| s.parse().ok());
            Ok((out, next))
        }

        fn person_asset_count(&mut self, pid: &str) -> Result<usize, ApiError> {
            let v = self.json(
                "GET",
                &format!("/people/{}/statistics", need_uuid(pid)?),
                None,
            )?;
            v["assets"]
                .as_u64()
                .map(|n| n as usize)
                .ok_or_else(|| ApiError("statistics without a count".into()))
        }

        fn rename_person(&mut self, pid: &str, name: &str) -> Result<(), ApiError> {
            self.call(
                "PUT",
                &format!("/people/{}", need_uuid(pid)?),
                Some(&json!({"name": name})),
            )
            .map(|_| ())
        }

        fn preview(&mut self, asset: &str) -> Result<Vec<u8>, ApiError> {
            Ok(self
                .call(
                    "GET",
                    &format!("/assets/{}/thumbnail?size=preview", need_uuid(asset)?),
                    None,
                )?
                .body)
        }
    }
}

/// Seconds since 1970 of an ISO 8601 UTC time like `2024-05-01T10:20:30.000Z`.
#[must_use]
pub fn unix_of_iso(t: &str) -> Option<i64> {
    let b = t.as_bytes();
    if b.len() < 19
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let n = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13)?, n(14..16)?, n(17..19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    // Days from civil (Howard Hinnant).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::{Detection, Quality};
    use crate::testutil::{Rng, noisy};

    /// Immich in memory.
    #[derive(Default)]
    struct Fake {
        people: BTreeMap<String, String>,
        faces: BTreeMap<String, (String, Option<String>, [i64; 4])>,
        assets: Vec<RemoteAsset>,
        n: u64,
    }

    impl Fake {
        fn uuid(&mut self) -> String {
            self.n += 1;
            format!("00000000-0000-4000-8000-{:012x}", self.n)
        }
        fn faces_of(&self, person: &str) -> usize {
            self.faces
                .values()
                .filter(|(_, p, _)| p.as_deref() == Some(person))
                .count()
        }
    }

    impl Api for Fake {
        fn people(&mut self) -> Result<Vec<RemotePerson>, ApiError> {
            Ok(self
                .people
                .iter()
                .map(|(id, name)| RemotePerson {
                    id: id.clone(),
                    name: name.clone(),
                })
                .collect())
        }
        fn create_person(&mut self, name: &str) -> Result<String, ApiError> {
            let id = self.uuid();
            self.people.insert(id.clone(), name.to_owned());
            Ok(id)
        }
        fn delete_person(&mut self, id: &str) -> Result<(), ApiError> {
            self.people.remove(id).ok_or(ApiError("no person".into()))?;
            for f in self.faces.values_mut() {
                if f.1.as_deref() == Some(id) {
                    f.1 = None;
                }
            }
            Ok(())
        }
        fn faces(&mut self, asset: &str) -> Result<Vec<RemoteFace>, ApiError> {
            Ok(self
                .faces
                .iter()
                .filter(|(_, f)| f.0 == asset)
                .map(|(id, (_, p, b))| RemoteFace {
                    id: id.clone(),
                    person: p.clone(),
                    x1: b[0],
                    y1: b[1],
                    x2: b[0] + b[2],
                    y2: b[1] + b[3],
                })
                .collect())
        }
        fn create_face(
            &mut self,
            asset: &str,
            person: &str,
            _: (u32, u32),
            b: [i64; 4],
        ) -> Result<(), ApiError> {
            let id = self.uuid();
            self.faces
                .insert(id, (asset.to_owned(), Some(person.to_owned()), b));
            Ok(())
        }
        fn reassign_face(&mut self, face: &str, person: &str) -> Result<(), ApiError> {
            self.faces
                .get_mut(face)
                .ok_or(ApiError("no face".into()))?
                .1 = Some(person.to_owned());
            Ok(())
        }
        fn delete_face(&mut self, face: &str) -> Result<(), ApiError> {
            self.faces
                .remove(face)
                .map(|_| ())
                .ok_or(ApiError("no face".into()))
        }
        fn assets(&mut self, page: u32) -> Result<(Vec<RemoteAsset>, Option<u32>), ApiError> {
            // Two per page, to test paging.
            let start = (page as usize - 1) * 2;
            let items: Vec<RemoteAsset> = self.assets.iter().skip(start).take(2).cloned().collect();
            let next = (start + 2 < self.assets.len()).then_some(page + 1);
            Ok((items, next))
        }
        fn preview(&mut self, asset: &str) -> Result<Vec<u8>, ApiError> {
            Ok(asset.as_bytes().to_vec())
        }
        fn person_asset_count(&mut self, id: &str) -> Result<usize, ApiError> {
            let assets: BTreeSet<&String> = self
                .faces
                .values()
                .filter(|(_, p, _)| p.as_deref() == Some(id))
                .map(|(a, _, _)| a)
                .collect();
            Ok(assets.len())
        }
        fn rename_person(&mut self, id: &str, name: &str) -> Result<(), ApiError> {
            name.clone_into(
                self.people
                    .get_mut(id)
                    .ok_or(ApiError("no person".into()))?,
            );
            Ok(())
        }
    }

    fn obs(e: Vec<f32>) -> Observation {
        let d = Detection {
            x: 10.0,
            y: 20.0,
            w: 100.0,
            h: 100.0,
            landmarks: [[0.0; 2]; 5],
            score: 0.95,
        };
        Observation {
            detection: d,
            quality: Quality {
                score: 0.95,
                size: 100.0,
                turn: 0.0,
            },
            good: true,
            embedding: e,
        }
    }

    /// Six photos of one unknown person, analysed by a stand-in model that
    /// looks the embedding up by asset id.
    fn setup() -> (Fake, BTreeMap<String, Vec<f32>>) {
        let mut r = Rng::new(21);
        let base = r.unit();
        let mut api = Fake::default();
        let mut embs = BTreeMap::new();
        for i in 0..6 {
            let id = api.uuid();
            api.assets.push(RemoteAsset {
                id: id.clone(),
                checksum: format!("c{i}"),
                taken_at: Some(1000 * i),
            });
            embs.insert(id, noisy(&mut r, &base, 0.6));
        }
        (api, embs)
    }

    fn run(
        api: &mut Fake,
        embs: &BTreeMap<String, Vec<f32>>,
        map: &mut Map,
        k: &mut Knowledge,
        p: &mut Photos,
    ) -> Report {
        let mut analyse = |b: &[u8]| -> Result<(u32, u32, Vec<Observation>), String> {
            let id = String::from_utf8(b.to_vec()).unwrap();
            Ok((1440, 1080, vec![obs(embs[&id].clone())]))
        };
        sync_once(
            api,
            &mut analyse,
            map,
            k,
            p,
            &family::Settings::default(),
            Limits {
                photos: 100,
                until: None,
            },
            false,
            false,
            &mut |_| {},
        )
        .unwrap()
    }

    #[test]
    fn a_new_person_becomes_a_group_and_naming_it_in_the_app_confirms_it() {
        let (mut api, embs) = setup();
        let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
        let rep = run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!(rep.analysed, 6);
        assert_eq!(map.groups.len(), 1);
        let gid = map.groups.keys().next().unwrap().clone();
        assert_eq!(api.faces_of(&gid), 6);
        assert_eq!(
            map.faces.len(),
            6,
            "every created face is found again by its box"
        );

        // The family names the group "Dana" in the app.
        api.people.insert(gid.clone(), "Dana".into());
        let rep = run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!(rep.analysed, 0, "nothing analysed twice");
        assert!(map.groups.is_empty());
        let (pid, person) = k.people.iter().next().unwrap();
        assert_eq!(person.name, "Dana");
        assert_eq!(map.people[pid], gid, "the same Immich person stays");
        assert_eq!(k.confirmed.len(), 6);
        assert_eq!(api.faces_of(&gid), 6);
        assert_eq!(rep.created_faces + rep.deleted_faces, 0);
    }

    #[test]
    fn deleting_a_person_in_the_app_or_here_removes_everything() {
        let (mut api, embs) = setup();
        let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        let gid = map.groups.keys().next().unwrap().clone();
        api.people.insert(gid.clone(), "Dana".into());
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        let pid = *k.people.keys().next().unwrap();

        delete_person(&mut api, &mut map, &mut k, &mut p, pid, true).unwrap();
        assert!(k.people.is_empty() && k.confirmed.is_empty());
        assert!(map.people.is_empty() && map.faces.is_empty());
        assert!(api.faces.is_empty() && api.people.is_empty());
        assert!(
            p.faces().is_empty(),
            "with forget_faces, the faces are gone from the photos file"
        );
    }

    #[test]
    fn a_face_moved_or_removed_in_the_app_is_an_answer() {
        let (mut api, embs) = setup();
        let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        let gid = map.groups.keys().next().unwrap().clone();
        api.people.insert(gid.clone(), "Dana".into());
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        let dana = *k.people.keys().next().unwrap();
        // The family adds "Noa" by hand and moves one face to her; ALP does
        // not know Noa, so the face is only "not Dana" and leaves Dana.
        let noa = api.create_person("Noa").unwrap();
        let (f0, (rf0, _)) = map
            .faces
            .iter()
            .next()
            .map(|(f, v)| (*f, v.clone()))
            .unwrap();
        api.reassign_face(&rf0, &noa).unwrap();
        // ...and removes another face entirely.
        let (f1, (rf1, _)) = map
            .faces
            .iter()
            .nth(1)
            .map(|(f, v)| (*f, v.clone()))
            .unwrap();
        api.delete_face(&rf1).unwrap();
        let rep = run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert!(rep.family_changes >= 2);
        assert!(k.rejected.contains(&(f0, dana)));
        assert!(k.not_faces.contains(&f1));
        assert_eq!(
            api.faces.get(&rf0).unwrap().1.as_deref(),
            Some(noa.as_str()),
            "the family's choice stays"
        );
        assert_eq!(api.faces_of(&gid), 4);
    }

    #[test]
    fn turning_off_removes_only_what_alp_made() {
        let (mut api, embs) = setup();
        let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        let theirs = api.create_person("Drawn by hand").unwrap();
        remove_everything(&mut api, &mut map).unwrap();
        assert!(api.faces.is_empty());
        assert_eq!(api.people.keys().collect::<Vec<_>>(), vec![&theirs]);
        assert_eq!(map, Map::default());
    }

    #[test]
    fn only_changed_photos_are_analysed_again_and_progress_is_saved() {
        let (mut api, embs) = setup();
        let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
        let mut saves = 0;
        let mut analyse = |b: &[u8]| -> Result<(u32, u32, Vec<Observation>), String> {
            Ok((
                1440,
                1080,
                vec![obs(embs[&String::from_utf8(b.to_vec()).unwrap()].clone())],
            ))
        };
        let s = family::Settings::default();
        // Stop after 4 photos, as if the power went off.
        let r = sync_once(
            &mut api,
            &mut analyse,
            &mut map,
            &mut k,
            &mut p,
            &s,
            Limits {
                photos: 4,
                until: None,
            },
            false,
            false,
            &mut |_| saves += 1,
        )
        .unwrap();
        assert_eq!((r.analysed, r.photos_total, r.photos_waiting), (4, 6, 2));
        assert!(!r.organised, "no deciding while photos are still waiting");
        let r = sync_once(
            &mut api,
            &mut analyse,
            &mut map,
            &mut k,
            &mut p,
            &s,
            Limits {
                photos: 100,
                until: None,
            },
            false,
            false,
            &mut |_| saves += 1,
        )
        .unwrap();
        assert_eq!(
            (r.analysed, r.photos_done),
            (2, 4),
            "it carries on where it stopped"
        );
        api.assets[0].checksum = "edited".into();
        let r = sync_once(
            &mut api,
            &mut analyse,
            &mut map,
            &mut k,
            &mut p,
            &s,
            Limits {
                photos: 100,
                until: None,
            },
            false,
            false,
            &mut |_| saves += 1,
        )
        .unwrap();
        assert_eq!((r.analysed, r.photos_done), (1, 5));
        assert_eq!(saves, 0, "fewer than CHECKPOINT_EVERY photos per run here");
    }

    #[test]
    fn photos_gone_from_the_service_are_forgotten() {
        let (mut api, embs) = setup();
        let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        api.assets.truncate(2);
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn map_text_round_trip_and_bad_ids() {
        let mut m = Map::default();
        m.people
            .insert(1, "00000000-0000-4000-8000-000000000001".into());
        m.groups
            .insert("00000000-0000-4000-8000-000000000002".into(), [3, 4].into());
        m.faces.insert(
            3,
            (
                "00000000-0000-4000-8000-000000000003".into(),
                "00000000-0000-4000-8000-000000000002".into(),
            ),
        );
        m.released.insert(9);
        assert_eq!(Map::decode(&m.encode()).unwrap(), m);
        assert!(Map::decode("alp-faces-immich 1\nperson 1 ../../etc\n").is_err());
        assert!(Map::decode("other\n").is_err());
        assert!(is_uuid("00000000-0000-4000-8000-000000000001"));
        assert!(!is_uuid("00000000-0000-4000-8000-00000000000/"));
    }

    #[test]
    fn iso_times() {
        assert_eq!(unix_of_iso("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(unix_of_iso("2024-02-29T12:00:00Z"), Some(1_709_208_000));
        assert_eq!(unix_of_iso("2024-13-01T00:00:00Z"), None);
        assert_eq!(unix_of_iso("yesterday"), None);
    }
}
