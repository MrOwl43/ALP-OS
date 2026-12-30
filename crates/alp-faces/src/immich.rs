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
use std::time::Instant;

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
pub struct ApiError {
    pub text: String,
    /// The HTTP status, when the photo service answered at all.
    pub status: Option<u16>,
}

impl ApiError {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            status: None,
        }
    }

    /// The thing asked for is not there (any more). Immich says 404, or 400
    /// ("no access") for a photo in the recycle bin, deleted or locked, and
    /// for a face or person that is gone. An ordinary event, never a reason
    /// to stop.
    #[must_use]
    pub fn gone(&self) -> bool {
        matches!(self.status, Some(400 | 404))
    }
}

/// `None` when it is gone ([`ApiError::gone`]).
fn if_there<T>(r: Result<T, ApiError>) -> Result<Option<T>, ApiError> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.gone() => Ok(None),
        Err(e) => Err(e),
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "photo service: {}", self.text)
    }
}

impl std::error::Error for ApiError {}

/// The parts of Immich's public API this module uses. [`Http`] is the real
/// one (feature `onnx`); tests use an in-memory fake.
pub trait Api {
    /// Only people with a photo that shows in the gallery: not those whose
    /// photos are all archived or in the recycle bin.
    fn people(&mut self) -> Result<Vec<RemotePerson>, ApiError>;
    /// One person's name, whether or not a photo of them shows.
    fn person_name(&mut self, id: &str) -> Result<String, ApiError>;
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
    /// All faces of `from` become `into`'s, and `from` goes
    /// (`POST /people/merge`, v3.3.3: the first one's name stays).
    fn merge_people(&mut self, into: &str, from: &str) -> Result<(), ApiError>;
}

/// What a run hands out to be saved while it works, so that a restart loses
/// little. Without this nothing would know what a killed run had made.
pub trait Keep {
    /// Progress in the photos ([`CHECKPOINT_EVERY`]).
    fn photos(&mut self, _: &mut Photos) {}
    /// Everything: after the family's changes were read, and before the
    /// photo service is written to. `false`: the face numbers are not saved.
    fn all(&mut self, _: &Knowledge, _: &mut Photos, _: &Map) -> bool {
        true
    }
    /// What was made in the photo service so far. Asked for often: the
    /// saver decides how often it writes, unless `now`.
    fn map(&mut self, _: &Map, _now: bool) {}
    /// Stop soon (face recognition was turned off).
    fn stop(&self) -> bool {
        false
    }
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

    /// Is this Immich person one ALP made?
    fn made(&self, remote: &str) -> bool {
        self.groups.contains_key(remote) || self.alp_person_of(remote).is_some()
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
    /// Nothing is left to do until something changes: every photo is read,
    /// and who is who is decided and written.
    pub settled: bool,
    /// Photos analysed before this run and still unchanged.
    pub photos_done: usize,
    pub analysed: usize,
    pub unreadable: usize,
    /// Photos the gallery has no preview of (yet): asked again next time.
    pub no_preview: usize,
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
    let mut remote: BTreeMap<String, String> =
        api.people()?.into_iter().map(|p| (p.id, p.name)).collect();
    // Not listed is not deleted: all their photos may be archived or in the
    // recycle bin. Forgotten (with every answer) only when really gone.
    for rid in map.people.values().chain(map.groups.keys()) {
        if !remote.contains_key(rid)
            && let Some(name) = if_there(api.person_name(rid))?
        {
            remote.insert(rid.clone(), name);
        }
    }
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
    let asset_of = photos.asset_of_faces();
    // ALP's faces of a person or group the family deleted are ALP's to clean
    // up, but not one they gave to somebody else before (audit K013-04).
    for f in orphans {
        let Some((rf, rp)) = map.faces.get(&f).cloned() else {
            continue;
        };
        if let Some(np) = given_away(api, asset_of.get(&f).copied(), &rf, &rp)? {
            moved(map, k, f, rf, Some(np));
            r.family_changes += 1;
        } else {
            if_there(api.delete_face(&rf))?;
            map.faces.remove(&f);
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
        let Some(n) = if_there(api.person_asset_count(&rid))? else {
            continue;
        };
        if full || map.counts.get(&rid) != Some(&n) {
            changed.insert(rid);
        }
    }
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
        // In the recycle bin or deleted: that says nothing about the faces.
        let Some(now) = if_there(api.faces(&asset))? else {
            continue;
        };
        let now: BTreeMap<String, Option<String>> =
            now.into_iter().map(|x| (x.id, x.person)).collect();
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
                    moved(map, k, f, rf, np.clone());
                    r.family_changes += 1;
                }
                Some(_) => {}
            }
        }
    }
    Ok(())
}

/// Who the family gave ALP's face `rf` to in the app, if it is no longer
/// with `rp`.
fn given_away(
    api: &mut dyn Api,
    asset: Option<&str>,
    rf: &str,
    rp: &str,
) -> Result<Option<String>, ApiError> {
    let now = match asset {
        Some(a) => if_there(api.faces(a))?,
        None => None,
    };
    Ok(now
        .into_iter()
        .flatten()
        .find(|x| x.id == rf)
        .and_then(|x| x.person)
        .filter(|p| p != rp))
}

/// The family gave face `f` (`rf` in the photo service) to `np`.
fn moved(map: &mut Map, k: &mut Knowledge, f: FaceId, rf: String, np: Option<String>) {
    for g in map.groups.values_mut() {
        g.remove(&f);
    }
    let np = np.unwrap_or_default();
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

/// The whole list of photos, newest first.
fn all_assets(api: &mut dyn Api) -> Result<Vec<RemoteAsset>, ApiError> {
    let mut all = Vec::new();
    let mut page = Some(1);
    while let Some(n) = page {
        let (assets, next) = api.assets(n)?;
        all.extend(assets.into_iter().filter(|a| is_uuid(&a.id)));
        page = next;
    }
    Ok(all)
}

/// Step 2: finds faces in photos not analysed yet or changed since, newest
/// first, within `limits`; `keep` saves progress every [`CHECKPOINT_EVERY`]
/// photos. Photos the service no longer lists are forgotten. `again`: also
/// those that could not be read before (once a day, audit K013-07).
pub fn analyse_new(
    api: &mut dyn Api,
    analyse: &mut Analyse<'_>,
    photos: &mut Photos,
    limits: Limits,
    again: bool,
    keep: &mut dyn Keep,
    r: &mut Report,
) -> Result<(), ApiError> {
    // The list first, the slow work after it: pages move up when photos are
    // deleted meanwhile, and photos that still exist would be missed.
    let assets = all_assets(api)?;
    let mut seen: BTreeSet<String> = assets.iter().map(|a| a.id.clone()).collect();
    if photos.iter().any(|(a, _)| !seen.contains(a)) {
        // Before anything is forgotten, a second look.
        seen.extend(all_assets(api)?.into_iter().map(|a| a.id));
    }
    r.photos_total = seen.len();
    photos.keep_only(&|a| seen.contains(a));
    for a in assets {
        let before = photos.get(&a.id);
        if before.is_some_and(|p| p.checksum == a.checksum && !(again && p.width == 0)) {
            r.photos_done += 1;
            continue;
        }
        if limits.reached(r) || keep.stop() {
            r.photos_waiting += 1;
            continue;
        }
        let bytes = match api.preview(&a.id) {
            Ok(b) => b,
            // This one photo has none (damaged, not made yet, deleted this
            // moment): the older ones must not wait for it.
            Err(e) if e.gone() || e.status == Some(500) => {
                r.no_preview += 1;
                continue;
            }
            Err(e) => return Err(e),
        };
        let (width, height, obs) = match analyse(&bytes) {
            Ok(x) => x,
            Err(_) => {
                r.unreadable += 1;
                if before.is_some_and(|p| !p.faces.is_empty()) {
                    // An edited photo: what was found in it before stays. Not
                    // "analysed": that would decide everything again each run.
                    continue;
                }
                // Kept as analysed with no faces (and no size), so it is not
                // tried on every run.
                (0, 0, Vec::new())
            }
        };
        let mut old = before.map_or_else(Vec::new, |p| p.faces.clone());
        let faces = obs
            .into_iter()
            .map(|o| {
                let mut f = StoredFace {
                    id: 0,
                    x: o.detection.x,
                    y: o.detection.y,
                    w: o.detection.w,
                    h: o.detection.h,
                    score: o.detection.score,
                    turn: o.quality.turn,
                    good: o.good,
                    embedding: family::quantise(&o.embedding),
                };
                // Read again: what the family said of a face stays with it.
                f.id = match old.iter().position(|x| same_face(x, &f)) {
                    Some(n) => old.swap_remove(n).id,
                    None => photos.new_face_id(),
                };
                f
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
            keep.photos(photos);
        }
    }
    Ok(())
}

/// The same face in the same place of a photo that was read again?
fn same_face(a: &StoredFace, b: &StoredFace) -> bool {
    let near = (a.w + a.h + b.w + b.h) / 20.0;
    let close = |x: f32, y: f32| (x - y).abs() <= near;
    close(a.x, b.x)
        && close(a.y, b.y)
        && close(a.x + a.w, b.x + b.w)
        && close(a.y + a.h, b.y + b.h)
        && family::dot(&a.embedding, &b.embedding) >= 0.7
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
    // At the edge there is still one pixel inside the picture.
    let x = clamp(f.x, p.width.saturating_sub(1));
    let y = clamp(f.y, p.height.saturating_sub(1));
    let w = (clamp(f.x + f.w, p.width) - x).max(1);
    let h = (clamp(f.y + f.h, p.height) - y).max(1);
    [x, y, w, h]
}

/// Step 3: writes the outcome to Immich: named people, suggested groups (as
/// unnamed people) and their faces. Hidden people are kept but not shown.
/// `keep` learns of everything as it is made; `Ok(false)`: stopped early.
pub fn push(
    api: &mut dyn Api,
    map: &mut Map,
    k: &Knowledge,
    photos: &Photos,
    out: &Outcome,
    keep: &mut dyn Keep,
    r: &mut Report,
) -> Result<bool, ApiError> {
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
        // Those the family took are not ALP's to show or to name.
        let faces: BTreeSet<FaceId> = g
            .iter()
            .copied()
            .filter(|f| !map.released.contains(f))
            .collect();
        if faces.is_empty() {
            continue;
        }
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
        for f in &faces {
            want.insert(*f, rid.clone());
        }
        map.groups.insert(rid, faces);
    }
    // Before the first face is drawn. (A person without a face shows
    // nowhere, so one made in the moment before a power cut does no harm.)
    keep.map(map, true);

    // Faces no longer wanted where they are.
    for (f, (rf, _)) in map.faces.clone() {
        if keep.stop() {
            return Ok(false);
        }
        if !want.contains_key(&f) {
            if_there(api.delete_face(&rf))?;
            map.faces.remove(&f);
            r.deleted_faces += 1;
        }
    }
    // Move, and collect what is new by photo.
    let mut new_on: BTreeMap<String, Vec<FaceId>> = BTreeMap::new();
    for (f, rid) in &want {
        match map.faces.get(f).cloned() {
            Some((_, rp)) if rp == *rid => {}
            Some((rf, _)) => {
                if keep.stop() {
                    return Ok(false);
                }
                if if_there(api.reassign_face(&rf, rid))?.is_some() {
                    map.faces.insert(*f, (rf, rid.clone()));
                    r.moved_faces += 1;
                } else {
                    map.faces.remove(f);
                }
                keep.map(map, false);
            }
            None => {
                if let Some((asset, _, _)) = locate(photos, &asset_of, *f) {
                    new_on.entry(asset.to_owned()).or_default().push(*f);
                }
            }
        }
    }
    // Groups that no longer form, once nothing is in them: their Immich person goes.
    for rid in map.groups.keys().cloned().collect::<Vec<_>>() {
        if !kept.contains(&rid) {
            // Named in the app during this run: the next one reads the name.
            if if_there(api.person_name(&rid))?.is_some_and(|n| !n.is_empty()) {
                continue;
            }
            if_there(api.delete_person(&rid))?;
            map.groups.remove(&rid);
        }
    }
    let mut known: BTreeSet<String> = map.faces.values().map(|(rf, _)| rf.clone()).collect();
    for (asset, faces) in new_on {
        if keep.stop() {
            return Ok(false);
        }
        let mut left: Vec<(FaceId, [i64; 4])> = faces
            .into_iter()
            .filter_map(|f| {
                locate(photos, &asset_of, f).map(|(_, photo, face)| (f, bbox(face, photo)))
            })
            .collect();
        // Drawn already, by a run that was cut off, or before the photo was
        // in the recycle bin: taken over, never drawn twice.
        let Some(there) = if_there(api.faces(&asset))? else {
            continue;
        };
        let mut taken = Vec::new();
        for (f, b) in &left {
            let Some(m) = there.iter().find(|m| !known.contains(&m.id) && at(m, b)) else {
                continue;
            };
            taken.push(*f);
            match m.person.as_deref() {
                Some(p) if !map.made(p) => {
                    // The family gave it to a person of their own meanwhile.
                    map.released.insert(*f);
                    continue;
                }
                Some(p) if p == want[f] => {}
                _ => {
                    if if_there(api.reassign_face(&m.id, &want[f]))?.is_none() {
                        continue;
                    }
                    r.moved_faces += 1;
                }
            }
            known.insert(m.id.clone());
            map.faces.insert(*f, (m.id.clone(), want[f].clone()));
        }
        left.retain(|(f, _)| !taken.contains(f));
        if left.is_empty() {
            keep.map(map, false);
            continue;
        }
        let Some(size) = photos.get(&asset).map(|p| (p.width, p.height)) else {
            continue;
        };
        for (f, b) in &left {
            if if_there(api.create_face(&asset, &want[f], size, *b))?.is_some() {
                r.created_faces += 1;
            }
        }
        // POST /faces returns nothing: find the new faces by their boxes
        // among those that were not there before (audit K013-06). One that is
        // not found is taken over by the next run, as after a power cut.
        known.extend(there.into_iter().map(|m| m.id));
        let there = if_there(api.faces(&asset))?.unwrap_or_default();
        for (f, b) in &left {
            if let Some(m) = there.iter().find(|m| {
                !known.contains(&m.id) && m.person.as_deref() == Some(want[f].as_str()) && at(m, b)
            }) {
                known.insert(m.id.clone());
                map.faces.insert(*f, (m.id.clone(), want[f].clone()));
            }
        }
        keep.map(map, false);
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
        if let Some(n) = if_there(api.person_asset_count(&rid))? {
            map.counts.insert(rid, n);
        }
    }
    // One that was not drawn, or not found again, is looked at once more.
    r.settled &= want
        .keys()
        .all(|f| map.faces.contains_key(f) || map.released.contains(f));
    Ok(true)
}

/// Is this the box ALP draws for a face? The same photo always gives the
/// same box, to the pixel.
fn at(m: &RemoteFace, [x, y, w, h]: &[i64; 4]) -> bool {
    m.x1 == *x && m.y1 == *y && m.x2 == x + w && m.y2 == y + h
}

/// One run: read the family's changes, analyse new photos within
/// `limits`, and decide and write back when the run caught up with the
/// archive, when the family changed something, or when `full` (once a day;
/// it also re-reads every person's photos). While a large archive is still
/// being worked through, runs only analyse, so deciding who is who does not
/// repeat over every face on every run. `organise_now` decides and writes
/// back as well (the family answered on the screen since the last run);
/// `unsettled` only once no photo is waiting (the run before did not get to
/// its end).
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
    unsettled: bool,
    keep: &mut dyn Keep,
) -> Result<Report, ApiError> {
    let mut r = Report::default();
    pull(api, map, k, photos, full, &mut r)?;
    keep.all(k, photos, map);
    let before = photos.len();
    analyse_new(api, analyse, photos, limits, full, keep, &mut r)?;
    if keep.stop() {
        return Ok(r);
    }
    // Photos that went take their faces with them.
    let news = r.analysed > 0 || photos.len() != before;
    r.settled = r.photos_waiting == 0;
    if (r.photos_waiting == 0 && (news || unsettled))
        || r.family_changes > 0
        || full
        || organise_now
    {
        let faces = photos.faces();
        let out = family::organise(&faces, k, settings);
        drop(faces);
        // Face numbers must be on the disk before anything points to them.
        if !keep.all(k, photos, map) {
            return Err(ApiError::new("the face files could not be saved"));
        }
        r.organised = push(api, map, k, photos, &out, keep, &mut r)?;
        r.settled &= r.organised;
        r.questions = out.questions;
    }
    Ok(r)
}

/// Deletes a person everywhere: in Immich, in what the family taught, and
/// the faces ALP drew for them. With `forget_faces`, their faces are also
/// removed from the photos file (they will not be suggested again).
///
/// The faces go one by one. After `until` it stops with an error; what is
/// gone by then stays gone, and the next call goes on from there.
#[allow(clippy::too_many_arguments)]
pub fn delete_person(
    api: &mut dyn Api,
    map: &mut Map,
    k: &mut Knowledge,
    photos: &mut Photos,
    person: PersonId,
    forget_faces: bool,
    until: Option<Instant>,
) -> Result<(), ApiError> {
    let mut mine: Vec<FaceId> = k
        .confirmed
        .iter()
        .filter(|(_, p)| **p == person)
        .map(|(f, _)| *f)
        .collect();
    if let Some(rid) = map.people.get(&person).cloned() {
        // Those ALP found by itself are theirs too.
        let mut gone = Vec::new();
        let all = delete_faces_of(api, map, k, photos, &rid, &mut mine, &mut gone, until);
        // Also after an error: the next try finds them on the map no more.
        if forget_faces {
            photos.forget_faces(&gone);
        }
        all?;
        if_there(api.delete_person(&rid))?;
        // Last: a try that failed half way must find them again.
        map.people.remove(&person);
    }
    let _ = k.delete_person(person);
    if forget_faces {
        photos.forget_faces(&mine);
    }
    Ok(())
}

/// Two people are one: `from` becomes `into`, here and in the photo service.
/// One that is gone, or both the same: nothing is left to do (`false`).
pub fn merge_people(
    api: &mut dyn Api,
    map: &mut Map,
    k: &mut Knowledge,
    questions: &mut [family::Question],
    from: PersonId,
    into: PersonId,
) -> Result<bool, ApiError> {
    if from == into || !k.people.contains_key(&from) {
        return Ok(false);
    }
    let Some(name) = k.people.get(&into).map(|p| p.name.clone()) else {
        return Ok(false);
    };
    // The service first: if it fails, nothing changed.
    if let Some(old) = map.people.get(&from).cloned() {
        // Deleted in the app a moment ago: the next sync reads that.
        let there = if_there(api.person_name(&old))?.is_some();
        match map.people.get(&into).cloned() {
            Some(new) if there && if_there(api.person_name(&new))?.is_some() => {
                api.merge_people(&new, &old)?;
                for (_, rp) in map.faces.values_mut().filter(|(_, rp)| *rp == old) {
                    rp.clone_from(&new);
                }
                // Counted again: nobody changed anything in the app.
                for rid in [&old, &new] {
                    map.counts.remove(rid);
                }
                if let Some(n) = if_there(api.person_asset_count(&new))? {
                    map.counts.insert(new, n);
                }
            }
            // Only `from` is there: it goes on under the other's name.
            None if there => {
                api.rename_person(&old, &name)?;
                map.people.insert(into, old);
            }
            _ => {}
        }
        map.people.remove(&from);
    }
    let _ = k.merge(from, into);
    for q in questions.iter_mut().filter(|q| q.person == from) {
        q.person = into;
    }
    Ok(true)
}

/// Deletes the faces ALP drew for the person `rid` in the photo service;
/// `gone` gets each one, also when it stops with an error.
#[allow(clippy::too_many_arguments)]
fn delete_faces_of(
    api: &mut dyn Api,
    map: &mut Map,
    k: &mut Knowledge,
    photos: &Photos,
    rid: &str,
    mine: &mut Vec<FaceId>,
    gone: &mut Vec<FaceId>,
    until: Option<Instant>,
) -> Result<(), ApiError> {
    let asset_of = photos.asset_of_faces();
    let theirs: Vec<(FaceId, String)> = map
        .faces
        .iter()
        .filter(|(_, (_, rp))| rp == rid)
        .map(|(f, (rf, _))| (*f, rf.clone()))
        .collect();
    let last = theirs.len();
    for (n, (f, rf)) in theirs.into_iter().enumerate() {
        // The map may be a day old: ask who has the face now.
        if let Some(np) = given_away(api, asset_of.get(&f).copied(), &rf, rid)? {
            mine.retain(|x| *x != f);
            moved(map, k, f, rf, Some(np));
        } else {
            if_there(api.delete_face(&rf))?;
            map.faces.remove(&f);
            gone.push(f);
        }
        if n + 1 < last && until.is_some_and(|t| Instant::now() >= t) {
            return Err(ApiError::new("many faces; the rest goes in the next run"));
        }
    }
    Ok(())
}

/// Face recognition turned off: removes every person and face ALP created
/// in Immich, whatever of it is still there.
pub fn remove_everything(api: &mut dyn Api, map: &mut Map) -> Result<(), ApiError> {
    for (f, (rf, _)) in map.faces.clone() {
        if_there(api.delete_face(&rf))?;
        map.faces.remove(&f);
    }
    for rid in map
        .people
        .values()
        .chain(map.groups.keys())
        .cloned()
        .collect::<Vec<_>>()
    {
        if_there(api.delete_person(&rid))?;
    }
    *map = Map::default();
    Ok(())
}

/// `off` could not reach the gallery: what was learned is gone, the map of
/// what was made there is not. Finishes that before anything else.
pub fn finish_off(
    api: Option<&mut dyn Api>,
    map: &mut Map,
    dir: &std::path::Path,
) -> Result<(), ApiError> {
    // A file that cannot be looked at counts as there: nothing is removed.
    let gone = |name| matches!(dir.join(name).try_exists(), Ok(false));
    if *map == Map::default() || !gone("knowledge.txt") || !gone("photos.log") {
        return Ok(());
    }
    // Face numbers start at 1 again: the old map would link them to the wrong
    // people.
    match api {
        Some(api) => remove_everything(api, map),
        None => Err(ApiError::new("no key to finish turning off")),
    }
}

/// New face numbers start above every one that anything still points to.
pub fn reserve_face_ids(photos: &mut Photos, k: &Knowledge, map: &Map) {
    // The photos file may have lost its last records, and with them its count.
    let used = k
        .confirmed
        .keys()
        .chain(k.rejected.iter().map(|(f, _)| f))
        .chain(&k.not_faces)
        .chain(map.faces.keys())
        .chain(&map.released)
        .chain(map.groups.values().flatten());
    if let Some(max) = used.max() {
        photos.reserve(*max);
    }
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
            .map_err(|e| ApiError::new(format!("{method} {path}: {e}")))?;
            if (200..300).contains(&r.status) {
                Ok(r)
            } else {
                Err(ApiError {
                    text: format!("{method} {path}: answer {}", r.status),
                    status: Some(r.status),
                })
            }
        }

        fn json(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, ApiError> {
            let r = self.call(method, path, body)?;
            r.json()
                .ok_or_else(|| ApiError::new(format!("{method} {path}: not JSON")))
        }
    }

    fn id(v: &Value) -> Result<String, ApiError> {
        v.as_str()
            .filter(|s| is_uuid(s))
            .map(str::to_owned)
            .ok_or_else(|| ApiError::new("bad id in answer"))
    }

    fn need_uuid(s: &str) -> Result<&str, ApiError> {
        if is_uuid(s) {
            Ok(s)
        } else {
            Err(ApiError::new("refusing a malformed id"))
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
                // Half a list would read as people the family deleted: only a
                // whole one counts (audit K013-01).
                let people = v["people"]
                    .as_array()
                    .ok_or_else(|| ApiError::new("a list of people without people"))?;
                for p in people {
                    out.push(RemotePerson {
                        id: id(&p["id"])?,
                        name: p["name"].as_str().unwrap_or("").to_owned(),
                    });
                }
                match (&v["hasNextPage"], people.len()) {
                    (Value::Bool(true), _) => {}
                    (Value::Bool(false), _) => return Ok(out),
                    // Optional in the photo service's description.
                    (Value::Null, n) if n < 500 => return Ok(out),
                    _ => return Err(ApiError::new("a list of people without its end")),
                }
            }
            Err(ApiError::new("the list of people does not end"))
        }

        fn person_name(&mut self, pid: &str) -> Result<String, ApiError> {
            let v = self.json("GET", &format!("/people/{}", need_uuid(pid)?), None)?;
            Ok(v["name"].as_str().unwrap_or("").to_owned())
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

        fn merge_people(&mut self, into: &str, from: &str) -> Result<(), ApiError> {
            let v = self.json(
                "POST",
                "/people/merge",
                Some(&json!({"ids": [need_uuid(into)?, need_uuid(from)?]})),
            )?;
            // It answers 200 also for one it could not merge.
            match v.as_array() {
                Some(all) if all.iter().all(|r| r["success"] == true) => Ok(()),
                _ => Err(ApiError::new("POST /people/merge: not merged")),
            }
        }

        fn faces(&mut self, asset: &str) -> Result<Vec<RemoteFace>, ApiError> {
            let v = self.json("GET", &format!("/faces?id={}", need_uuid(asset)?), None)?;
            let mut out = Vec::new();
            // Read wrong, each face would count as one the family removed
            // (audit K013-03).
            let faces = v
                .as_array()
                .ok_or_else(|| ApiError::new("a list of faces that is none"))?;
            for f in faces {
                let n = |k: &str| f[k].as_i64().unwrap_or(-1);
                out.push(RemoteFace {
                    id: id(&f["id"])?,
                    person: match &f["person"] {
                        Value::Null => None,
                        p => Some(id(&p["id"])?),
                    },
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
            // Photos missing here are forgotten with their faces (audit K013-02).
            let items = v["assets"]["items"]
                .as_array()
                .ok_or_else(|| ApiError::new("a list of photos without photos"))?;
            for a in items {
                out.push(RemoteAsset {
                    id: id(&a["id"])?,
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
            let next = match &v["assets"]["nextPage"] {
                Value::Null => None,
                n => Some(
                    n.as_str()
                        .and_then(|s| s.parse().ok())
                        .or_else(|| n.as_u64().and_then(|n| u32::try_from(n).ok()))
                        .filter(|n| *n > page)
                        .ok_or_else(|| ApiError::new("a list of photos without its next page"))?,
                ),
            };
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
                .ok_or_else(|| ApiError::new("statistics without a count"))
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

/// Seconds since 1970 of an ISO 8601 UTC time like `2024-05-01T10:20:30.000Z`;
/// `None` for another zone or a day that is not in the calendar.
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
    // Digits only: "-1" and "+1" are numbers too.
    let n = |r: std::ops::Range<usize>| {
        let x = t.get(r).filter(|x| x.bytes().all(|b| b.is_ascii_digit()))?;
        x.parse::<i64>().ok()
    };
    let end = t.get(19..)?;
    let end = end.strip_suffix('Z').unwrap_or(end);
    let fraction = |f: &str| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit());
    if !end.is_empty() && !end.strip_prefix('.').is_some_and(fraction) {
        return None;
    }
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let days = match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1..=12).contains(&m) || !(1..=days).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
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
        /// Photos without a preview.
        bare: BTreeSet<String>,
        /// Writes until the program is killed.
        dies_after: Option<usize>,
        /// Deletes this photo after the first page of the list was read.
        deletes: Option<String>,
        n: u64,
    }

    fn gone() -> ApiError {
        ApiError {
            text: "answer 400".into(),
            status: Some(400),
        }
    }

    impl Fake {
        fn uuid(&mut self) -> String {
            self.n += 1;
            format!("00000000-0000-4000-8000-{:012x}", self.n)
        }
        /// As Immich 3.3.3: no access to a photo that is deleted or in the
        /// recycle bin, nor to its faces.
        fn there(&self, asset: &str) -> Result<(), ApiError> {
            let there = self.assets.iter().any(|a| a.id == asset);
            there.then_some(()).ok_or_else(gone)
        }
        fn wrote(&mut self) -> Result<(), ApiError> {
            match &mut self.dies_after {
                Some(0) => Err(ApiError::new("killed")),
                Some(n) => {
                    *n -= 1;
                    Ok(())
                }
                None => Ok(()),
            }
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
            // Only people with a face on a photo that shows.
            Ok(self
                .people
                .iter()
                .filter(|(id, _)| {
                    self.faces
                        .values()
                        .any(|(a, p, _)| p.as_ref() == Some(*id) && self.there(a).is_ok())
                })
                .map(|(id, name)| RemotePerson {
                    id: id.clone(),
                    name: name.clone(),
                })
                .collect())
        }
        fn person_name(&mut self, id: &str) -> Result<String, ApiError> {
            self.people.get(id).cloned().ok_or_else(gone)
        }
        fn create_person(&mut self, name: &str) -> Result<String, ApiError> {
            self.wrote()?;
            let id = self.uuid();
            self.people.insert(id.clone(), name.to_owned());
            Ok(id)
        }
        fn delete_person(&mut self, id: &str) -> Result<(), ApiError> {
            self.wrote()?;
            self.people.remove(id).ok_or(gone())?;
            for f in self.faces.values_mut() {
                if f.1.as_deref() == Some(id) {
                    f.1 = None;
                }
            }
            Ok(())
        }
        fn merge_people(&mut self, into: &str, from: &str) -> Result<(), ApiError> {
            if !self.people.contains_key(into) {
                return Err(gone());
            }
            self.people.remove(from).ok_or(gone())?;
            for f in self.faces.values_mut() {
                if f.1.as_deref() == Some(from) {
                    f.1 = Some(into.to_owned());
                }
            }
            Ok(())
        }
        fn faces(&mut self, asset: &str) -> Result<Vec<RemoteFace>, ApiError> {
            self.there(asset)?;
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
            self.wrote()?;
            self.there(asset)?;
            let id = self.uuid();
            self.faces
                .insert(id, (asset.to_owned(), Some(person.to_owned()), b));
            Ok(())
        }
        fn reassign_face(&mut self, face: &str, person: &str) -> Result<(), ApiError> {
            self.faces.get_mut(face).ok_or(gone())?.1 = Some(person.to_owned());
            Ok(())
        }
        fn delete_face(&mut self, face: &str) -> Result<(), ApiError> {
            self.wrote()?;
            let asset = self.faces.get(face).ok_or_else(gone)?.0.clone();
            self.there(&asset)?;
            self.faces.remove(face).map(|_| ()).ok_or(gone())
        }
        fn assets(&mut self, page: u32) -> Result<(Vec<RemoteAsset>, Option<u32>), ApiError> {
            // Two per page, to test paging.
            let start = (page as usize - 1) * 2;
            let items: Vec<RemoteAsset> = self.assets.iter().skip(start).take(2).cloned().collect();
            let next = (start + 2 < self.assets.len()).then_some(page + 1);
            if let Some(gone) = self.deletes.take() {
                self.assets.retain(|a| a.id != gone);
            }
            Ok((items, next))
        }
        fn preview(&mut self, asset: &str) -> Result<Vec<u8>, ApiError> {
            if self.bare.contains(asset) {
                return Err(gone());
            }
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
            name.clone_into(self.people.get_mut(id).ok_or(gone())?);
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

    struct Nothing;
    impl Keep for Nothing {}

    /// Counts the saves of the photos; keeps the last map, as the disk does.
    #[derive(Default)]
    struct Disk {
        photos: usize,
        map: Map,
        stop_after: Option<usize>,
        maps: usize,
    }
    impl Keep for Disk {
        fn photos(&mut self, _: &mut Photos) {
            self.photos += 1;
        }
        fn all(&mut self, _: &Knowledge, _: &mut Photos, m: &Map) -> bool {
            self.map = m.clone();
            true
        }
        fn map(&mut self, m: &Map, now: bool) {
            self.maps += 1;
            if now {
                self.map = m.clone();
            }
        }
        fn stop(&self) -> bool {
            self.stop_after.is_some_and(|n| self.maps >= n)
        }
    }

    fn run(
        api: &mut Fake,
        embs: &BTreeMap<String, Vec<f32>>,
        map: &mut Map,
        k: &mut Knowledge,
        p: &mut Photos,
    ) -> Report {
        try_run(api, embs, map, k, p, &mut Nothing).unwrap()
    }

    /// The run after one that did not come to its end.
    fn again(
        api: &mut Fake,
        embs: &BTreeMap<String, Vec<f32>>,
        map: &mut Map,
        k: &mut Knowledge,
        p: &mut Photos,
    ) {
        sync(api, embs, map, k, p, &mut Nothing, true).unwrap();
    }

    fn try_run(
        api: &mut Fake,
        embs: &BTreeMap<String, Vec<f32>>,
        map: &mut Map,
        k: &mut Knowledge,
        p: &mut Photos,
        keep: &mut dyn Keep,
    ) -> Result<Report, ApiError> {
        sync(api, embs, map, k, p, keep, false)
    }

    fn sync(
        api: &mut Fake,
        embs: &BTreeMap<String, Vec<f32>>,
        map: &mut Map,
        k: &mut Knowledge,
        p: &mut Photos,
        keep: &mut dyn Keep,
        organise_now: bool,
    ) -> Result<Report, ApiError> {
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
            organise_now,
            false,
            keep,
        )
    }

    /// Analysed, and the group named "Dana" in the app.
    fn with_dana() -> (Fake, BTreeMap<String, Vec<f32>>, Map, Knowledge, Photos) {
        let (mut api, embs) = setup();
        let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        let gid = map.groups.keys().next().unwrap().clone();
        api.people.insert(gid, "Dana".into());
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!(map.people.len(), 1);
        (api, embs, map, k, p)
    }

    #[test]
    fn a_deleted_photo_of_a_known_person_stops_nothing() {
        let (mut api, embs, mut map, mut k, mut p) = with_dana();
        let binned = api.assets.remove(0);
        let r = run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert!(r.organised && r.settled);
        // Nothing changed since: nothing is decided or written again.
        let r = run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert!(!r.organised && r.settled);
        assert_eq!((p.len(), map.faces.len()), (5, 5));
        // Out of the recycle bin again: its face is taken over, not doubled.
        api.assets.insert(0, binned);
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!((map.faces.len(), api.faces.len()), (6, 6));
        // And turning off finishes with a photo in the bin.
        api.assets.remove(0);
        remove_everything(&mut api, &mut map).unwrap();
        assert!(api.people.is_empty());
        assert_eq!(map, Map::default());
    }

    #[test]
    fn a_photo_without_a_preview_is_passed_over_and_asked_again() {
        let (mut api, embs) = setup();
        let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
        let first = api.assets[0].id.clone();
        api.bare.insert(first.clone());
        let r = run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!((r.analysed, r.no_preview, r.organised), (5, 1, true));
        api.bare.clear();
        let r = run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!((r.analysed, r.no_preview), (1, 0));
    }

    #[test]
    fn a_run_that_is_killed_while_writing_leaves_nothing_double() {
        for writes in 1..7 {
            let (mut api, embs) = setup();
            let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
            api.dies_after = Some(writes);
            let mut disk = Disk::default();
            assert!(try_run(&mut api, &embs, &mut map, &mut k, &mut p, &mut disk).is_err());
            // The next start knows only what was on the disk.
            api.dies_after = None;
            let mut map = disk.map;
            again(&mut api, &embs, &mut map, &mut k, &mut p);
            assert_eq!((api.people.len(), api.faces.len()), (1, 6), "{writes}");
            assert_eq!(map.faces.len(), 6);
            remove_everything(&mut api, &mut map).unwrap();
            assert!(api.people.is_empty() && api.faces.is_empty());
        }
    }

    #[test]
    fn turned_off_while_writing_it_stops_and_knows_what_it_made() {
        let (mut api, embs) = setup();
        let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
        let mut disk = Disk {
            stop_after: Some(3),
            ..Disk::default()
        };
        let r = try_run(&mut api, &embs, &mut map, &mut k, &mut p, &mut disk).unwrap();
        assert!(!r.organised);
        assert_eq!((map.faces.len(), api.faces.len()), (2, 2));
        remove_everything(&mut api, &mut map).unwrap();
        assert!(api.people.is_empty() && api.faces.is_empty());
    }

    #[test]
    fn a_person_whose_photos_are_all_in_the_bin_is_not_forgotten() {
        let (mut api, embs, mut map, mut k, mut p) = with_dana();
        let all = std::mem::take(&mut api.assets);
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!(k.people.values().next().unwrap().name, "Dana");
        assert_eq!(map.people.len(), 1);
        api.assets = all;
        // Deleted in the app: that is forgotten.
        let gid = map.people.values().next().unwrap().clone();
        api.delete_person(&gid).unwrap();
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert!(k.people.is_empty());
    }

    /// Audit K013-04: given to somebody else first, then the person deleted.
    #[test]
    fn a_face_moved_before_its_person_was_deleted_stays() {
        let (mut api, embs, mut map, mut k, mut p) = with_dana();
        let noa = api.create_person("Noa").unwrap();
        let (f0, (rf0, dana)) = map
            .faces
            .iter()
            .next()
            .map(|(f, v)| (*f, v.clone()))
            .unwrap();
        api.reassign_face(&rf0, &noa).unwrap();
        api.delete_person(&dana).unwrap();
        let asset = p.asset_of_faces()[&f0].to_owned();
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!(api.faces[&rf0], (asset, Some(noa), api.faces[&rf0].2));
        assert!(map.released.contains(&f0) && !map.faces.contains_key(&f0));
    }

    /// Audit K013-07: a failure is not "no faces" for good.
    #[test]
    fn a_photo_that_could_not_be_read_is_tried_again() {
        let (mut api, _, _, _, mut p) = with_dana();
        let mut broken = |_: &[u8]| -> Result<_, String> { Err("no memory".into()) };
        let lim = Limits {
            photos: 100,
            until: None,
        };
        let mut r = Report::default();
        // An edited photo keeps what was found in it.
        api.assets[0].checksum = "new".into();
        let id = api.assets[0].id.clone();
        analyse_new(
            &mut api,
            &mut broken,
            &mut p,
            lim,
            false,
            &mut Nothing,
            &mut r,
        )
        .unwrap();
        assert_eq!((r.unreadable, p.get(&id).unwrap().faces.len()), (1, 1));
        // Not analysed: its new checksum is not stored.
        assert_eq!(r.analysed, 0);
        // A new one is asked for again once a day, not at every run.
        let mut p = Photos::default();
        analyse_new(
            &mut api,
            &mut broken,
            &mut p,
            lim,
            false,
            &mut Nothing,
            &mut r,
        )
        .unwrap();
        for (again, tried) in [(false, 0), (true, 6)] {
            let mut r = Report::default();
            analyse_new(
                &mut api,
                &mut broken,
                &mut p,
                lim,
                again,
                &mut Nothing,
                &mut r,
            )
            .unwrap();
            assert_eq!(r.unreadable, tried);
        }
    }

    #[test]
    fn a_photo_deleted_while_the_list_is_read_drops_no_other() {
        let (mut api, embs, mut map, mut k, mut p) = with_dana();
        let ids: BTreeSet<FaceId> = map.faces.keys().copied().collect();
        api.deletes = Some(api.assets[0].id.clone());
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!(
            map.faces.len(),
            6,
            "the third photo moved to a page read before"
        );
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!(map.faces.len(), 5);
        assert!(map.faces.keys().all(|f| ids.contains(f)), "no new numbers");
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

        delete_person(&mut api, &mut map, &mut k, &mut p, pid, true, None).unwrap();
        assert!(k.people.is_empty() && k.confirmed.is_empty());
        assert!(map.people.is_empty() && map.faces.is_empty());
        assert!(api.faces.is_empty() && api.people.is_empty());
        assert!(
            p.faces().is_empty(),
            "with forget_faces, the faces are gone from the photos file"
        );
    }

    /// Two people of three photos each, both named, by two unlike faces.
    fn two_named() -> (Fake, BTreeMap<String, Vec<f32>>, Map, Knowledge, Photos) {
        let mut r = Rng::new(33);
        let (one, two) = (r.unit(), r.unit());
        let mut api = Fake::default();
        let mut embs = BTreeMap::new();
        for i in 0..12 {
            let id = api.uuid();
            api.assets.push(RemoteAsset {
                id: id.clone(),
                checksum: format!("c{i}"),
                taken_at: Some(1000 * i),
            });
            let base = if i < 6 { &one } else { &two };
            embs.insert(id, noisy(&mut r, base, 0.6));
        }
        let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        let gids: Vec<String> = map.groups.keys().cloned().collect();
        assert_eq!(gids.len(), 2);
        for (gid, name) in gids.iter().zip(["Dana", "Dana B"]) {
            api.people.insert(gid.clone(), name.into());
        }
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!(k.people.len(), 2);
        (api, embs, map, k, p)
    }

    fn named(k: &Knowledge, name: &str) -> PersonId {
        *k.people.iter().find(|(_, p)| p.name == name).unwrap().0
    }

    #[test]
    fn two_people_become_one_here_and_in_the_app() {
        let (mut api, embs, mut map, mut k, mut p) = two_named();
        let (dana, other) = (named(&k, "Dana"), named(&k, "Dana B"));
        let (f, _) = k.confirmed.iter().find(|(_, p)| **p == dana).unwrap();
        k.rejected.insert((*f, other));
        merge_people(&mut api, &mut map, &mut k, &mut [], other, dana).unwrap();
        assert_eq!(k.people.len(), 1);
        assert_eq!(api.people.values().collect::<Vec<_>>(), ["Dana"]);
        let rid = map.people[&dana].clone();
        assert_eq!(api.faces_of(&rid), 12);
        assert!(k.rejected.is_empty(), "nobody is both her and not her");
        let sure = k.confirmed.clone();
        // The next runs find nothing to change, and nobody is split again.
        for _ in 0..2 {
            let rep = run(&mut api, &embs, &mut map, &mut k, &mut p);
            assert_eq!(rep.family_changes, 0);
        }
        assert_eq!((k.people.len(), &k.confirmed), (1, &sure));
        assert_eq!(api.faces_of(&rid), 12);
        // Said twice: nothing is left to do.
        merge_people(&mut api, &mut map, &mut k, &mut [], other, dana).unwrap();
    }

    #[test]
    fn two_people_merged_in_the_app_are_one_here() {
        let (mut api, embs, mut map, mut k, mut p) = two_named();
        let (dana, other) = (named(&k, "Dana"), named(&k, "Dana B"));
        let (into, from) = (map.people[&dana].clone(), map.people[&other].clone());
        api.merge_people(&into, &from).unwrap();
        for _ in 0..2 {
            run(&mut api, &embs, &mut map, &mut k, &mut p);
        }
        assert_eq!(k.people.keys().collect::<Vec<_>>(), [&dana]);
        assert_eq!(api.faces_of(&into), 12);
        assert_eq!(api.people.len(), 1);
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
        let mut saves = Disk::default();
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
            true,
            &mut saves,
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
            false,
            &mut saves,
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
            false,
            &mut saves,
        )
        .unwrap();
        assert_eq!((r.analysed, r.photos_done), (1, 5));
        assert_eq!(
            saves.photos, 0,
            "fewer than CHECKPOINT_EVERY photos per run here"
        );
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
    fn an_off_that_could_not_reach_the_gallery_is_finished_first() {
        let (mut api, embs, mut map, _, _) = with_dana();
        let old = map.people.values().next().unwrap().clone();
        // Off and on again: knowledge and photos are gone, the map is left.
        let dir = std::env::temp_dir().join(format!("alp-faces-off-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        finish_off(Some(&mut api), &mut map, &dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(map, Map::default());
        assert!(api.people.is_empty() && api.faces.is_empty());
        let (mut k, mut p) = (Knowledge::default(), Photos::default());
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        assert!(!api.people.contains_key(&old));
    }

    #[test]
    fn removing_a_person_keeps_a_face_the_family_moved_away() {
        let (mut api, _, mut map, mut k, mut p) = with_dana();
        let pid = *k.people.keys().next().unwrap();
        let noa = api.create_person("Noa").unwrap();
        let (f0, (rf0, _)) = map
            .faces
            .iter()
            .next()
            .map(|(f, v)| (*f, v.clone()))
            .unwrap();
        api.reassign_face(&rf0, &noa).unwrap();
        delete_person(&mut api, &mut map, &mut k, &mut p, pid, true, None).unwrap();
        assert_eq!(api.faces[&rf0].1.as_deref(), Some(noa.as_str()));
        assert_eq!(api.faces.len(), 1);
        // Theirs from now on, and not forgotten with Dana.
        assert!(map.released.contains(&f0) && p.find(f0).is_some());
    }

    #[test]
    fn removing_a_person_that_failed_half_way_works_the_next_time() {
        for (after, forget) in [(0, false), (0, true), (2, false), (2, true)] {
            let (mut api, _, mut map, mut k, mut p) = with_dana();
            let pid = *k.people.keys().next().unwrap();
            let rid = map.people[&pid].clone();
            // Faces ALP found by itself, not confirmed by the family.
            let theirs: Vec<FaceId> = map.faces.keys().copied().collect();
            k.confirmed.retain(|f, _| *f == theirs[4]);
            api.dies_after = Some(after);
            assert!(delete_person(&mut api, &mut map, &mut k, &mut p, pid, forget, None).is_err());
            api.dies_after = None;
            delete_person(&mut api, &mut map, &mut k, &mut p, pid, forget, None).unwrap();
            assert!(!api.people.contains_key(&rid) && !map.people.contains_key(&pid));
            assert!(theirs.iter().all(|f| p.find(*f).is_none() == forget));
        }
    }

    #[test]
    fn a_person_with_very_many_faces_is_removed_in_several_calls() {
        let (mut api, _, mut map, mut k, mut p) = with_dana();
        let pid = *k.people.keys().next().unwrap();
        let now = Some(Instant::now());
        let mut left = map.faces.len();
        assert!(left > 2);
        while left > 1 {
            assert!(delete_person(&mut api, &mut map, &mut k, &mut p, pid, true, now).is_err());
            left -= 1;
            assert_eq!((map.faces.len(), api.faces.len()), (left, left));
        }
        delete_person(&mut api, &mut map, &mut k, &mut p, pid, true, now).unwrap();
        assert!(api.faces.is_empty() && api.people.is_empty() && k.people.is_empty());
    }

    #[test]
    fn a_name_given_during_a_long_run_is_not_lost() {
        let (mut api, embs) = setup();
        let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
        run(&mut api, &embs, &mut map, &mut k, &mut p);
        let gid = map.groups.keys().next().unwrap().clone();
        // Named after `pull`, and this decision no longer forms the group.
        api.people.insert(gid.clone(), "Dana".into());
        let out = Outcome::default();
        let mut r = Report::default();
        push(&mut api, &mut map, &k, &p, &out, &mut Nothing, &mut r).unwrap();
        assert_eq!(api.people.get(&gid).map(String::as_str), Some("Dana"));
        again(&mut api, &embs, &mut map, &mut k, &mut p);
        assert_eq!(k.people.values().next().unwrap().name, "Dana");
        assert_eq!(map.people.values().next(), Some(&gid));
    }

    #[test]
    fn nothing_points_to_face_numbers_that_were_not_saved() {
        struct Full;
        impl Keep for Full {
            fn all(&mut self, _: &Knowledge, _: &mut Photos, _: &Map) -> bool {
                false
            }
        }
        let (mut api, embs) = setup();
        let (mut map, mut k, mut p) = (Map::default(), Knowledge::default(), Photos::default());
        assert!(try_run(&mut api, &embs, &mut map, &mut k, &mut p, &mut Full).is_err());
        assert!(api.people.is_empty() && api.faces.is_empty() && map == Map::default());
    }

    #[test]
    fn face_numbers_in_use_are_never_given_again() {
        let mut p = Photos::default();
        let mut k = Knowledge::default();
        let mut map = Map::default();
        k.mark_not_a_face(7);
        map.released.insert(9);
        reserve_face_ids(&mut p, &k, &map);
        assert_eq!(p.new_face_id(), 10);
        k.reject(20, 1);
        reserve_face_ids(&mut p, &k, &map);
        assert_eq!(p.new_face_id(), 21);
        map.groups.insert("g".into(), [30].into());
        reserve_face_ids(&mut p, &k, &map);
        assert_eq!(p.new_face_id(), 31);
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
        for bad in [
            "2026-02-30T10:00:00Z",
            "2026-02-28T10:00:00+02:00",
            "2026-02-28T-1:00:00Z",
        ] {
            assert_eq!(unix_of_iso(bad), None, "{bad}");
        }
    }
}
