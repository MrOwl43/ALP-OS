// SPDX-License-Identifier: AGPL-3.0-or-later
//! The faces found in each photo, with their embeddings (ADR 0052).
//!
//! One append-only file in the encrypted index, `photos.log`, mode 0600.
//! Every change appends a small record, so saving progress costs the size of
//! the change, not of the archive (owner, 2026-12-22: hundreds of GB to
//! terabytes). When more than half the file is outdated it is rewritten
//! once, atomically. A record cut short by a power cut is detected by its
//! checksum and dropped; everything before it is kept.
//!
//! Embeddings take one byte per number (`family::quantise`), about 0.55 KB a
//! face with its box. They describe faces, so they are as sensitive as the
//! photos: they never leave the box and are deleted with the person or when
//! face recognition is turned off.
//!
//! Format, little-endian: `ALPFACES2\n`, next face id (u64), then records:
//! length (u32), payload, FNV-1a 32 of the payload (u32). Payload kind 1:
//! photo (id, checksum, taken-at, width, height, faces); kind 2: photo
//! removed (id). A later record for the same photo replaces the earlier.

use crate::family::{Face, FaceId};
use crate::model::EMBEDDING_DIM;
use crate::store::StoreError;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const MAGIC: &[u8] = b"ALPFACES2\n";
const HEADER: usize = MAGIC.len() + 8;
/// Largest record accepted (a photo with 2,000 faces), against a damaged
/// length field.
const MAX_RECORD: usize = 2_000 * (37 + EMBEDDING_DIM) + 4096;

/// Where the file lives on the box (inside the encrypted index).
pub const DEFAULT_PATH: &str = "/var/lib/alp-index/alp/faces/photos.log";

#[derive(Debug, Clone, PartialEq)]
pub struct StoredFace {
    pub id: FaceId,
    /// Box in pixels of the analysed picture.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub score: f32,
    pub turn: f32,
    pub good: bool,
    /// Quantised unit embedding (`family::quantise`).
    pub embedding: Vec<i8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Photo {
    /// The photo service's checksum of the file: a changed file is analysed
    /// again, an unchanged one never.
    pub checksum: String,
    pub taken_at: Option<i64>,
    /// Size of the analysed picture (the photo service's preview).
    pub width: u32,
    pub height: u32,
    pub faces: Vec<StoredFace>,
}

/// All analysed photos, in memory, with the changes not yet written.
#[derive(Debug, Clone, Default)]
pub struct Photos {
    photos: BTreeMap<String, Photo>,
    /// Size of each photo's latest record, to decide when to rewrite.
    sizes: BTreeMap<String, usize>,
    next_face: FaceId,
    pending: Vec<u8>,
    /// Good bytes in the file (header included) when last read or written.
    file_bytes: u64,
}

impl PartialEq for Photos {
    fn eq(&self, o: &Self) -> bool {
        self.photos == o.photos && self.next_face == o.next_face
    }
}

impl Photos {
    /// A new, never reused face id.
    pub fn new_face_id(&mut self) -> FaceId {
        self.next_face = self.next_face.max(1);
        let id = self.next_face;
        self.next_face += 1;
        id
    }

    /// `id` is in use somewhere: new ids start above it.
    pub(crate) fn reserve(&mut self, id: FaceId) {
        self.next_face = self.next_face.max(id.saturating_add(1));
    }

    #[must_use]
    pub fn get(&self, asset: &str) -> Option<&Photo> {
        self.photos.get(asset)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.photos.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.photos.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Photo)> {
        self.photos.iter()
    }

    #[must_use]
    pub fn face_count(&self) -> usize {
        self.photos.values().map(|p| p.faces.len()).sum()
    }

    /// Changes not yet written by [`flush`].
    #[must_use]
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Adds or replaces a photo (written by the next [`flush`]).
    pub fn put(&mut self, asset: &str, photo: Photo) {
        for f in &photo.faces {
            self.next_face = self.next_face.max(f.id.saturating_add(1));
        }
        let rec = record(&photo_payload(asset, &photo));
        self.sizes.insert(asset.to_owned(), rec.len());
        self.pending.extend(rec);
        self.photos.insert(asset.to_owned(), photo);
    }

    /// Removes a photo the photo service no longer has, with its faces.
    pub fn remove(&mut self, asset: &str) {
        if self.photos.remove(asset).is_some() {
            self.sizes.remove(asset);
            let mut p = vec![2u8];
            put_str(&mut p, asset);
            self.pending.extend(record(&p));
        }
    }

    /// Photos the photo service no longer has are dropped with their faces.
    pub fn keep_only(&mut self, keep: &dyn Fn(&str) -> bool) {
        let gone: Vec<String> = self.photos.keys().filter(|a| !keep(a)).cloned().collect();
        for a in gone {
            self.remove(&a);
        }
    }

    /// Every face as the family layer wants it. Photo numbers follow asset
    /// id order.
    #[must_use]
    pub fn faces(&self) -> Vec<Face> {
        let mut out = Vec::with_capacity(self.face_count());
        for (n, p) in self.photos.values().enumerate() {
            for f in &p.faces {
                out.push(Face {
                    id: f.id,
                    photo: n as u64,
                    taken_at: p.taken_at,
                    good: f.good,
                    embedding: f.embedding.clone(),
                });
            }
        }
        out
    }

    /// Where a face is: its asset id, photo and stored face.
    #[must_use]
    pub fn find(&self, face: FaceId) -> Option<(&str, &Photo, &StoredFace)> {
        self.photos.iter().find_map(|(a, p)| {
            p.faces
                .iter()
                .find(|f| f.id == face)
                .map(|f| (a.as_str(), p, f))
        })
    }

    /// The asset of every face, for many lookups at once.
    #[must_use]
    pub fn asset_of_faces(&self) -> BTreeMap<FaceId, &str> {
        let mut m = BTreeMap::new();
        for (a, p) in &self.photos {
            for f in &p.faces {
                m.insert(f.id, a.as_str());
            }
        }
        m
    }

    /// Forgets the faces with these ids (their photos stay analysed, so the
    /// faces are not found again).
    pub fn forget_faces(&mut self, ids: &[FaceId]) -> usize {
        let ids: BTreeSet<FaceId> = ids.iter().copied().collect();
        let mut changed = Vec::new();
        let mut n = 0;
        for (a, p) in &self.photos {
            if !p.faces.iter().any(|f| ids.contains(&f.id)) {
                continue;
            }
            let keep: Vec<StoredFace> = p
                .faces
                .iter()
                .filter(|f| !ids.contains(&f.id))
                .cloned()
                .collect();
            n += p.faces.len() - keep.len();
            changed.push((
                a.clone(),
                Photo {
                    checksum: p.checksum.clone(),
                    faces: keep,
                    ..*p
                },
            ));
        }
        for (a, p) in changed {
            self.put(&a, p);
        }
        n
    }

    fn live_bytes(&self) -> u64 {
        (HEADER + self.sizes.values().sum::<usize>()) as u64
    }
}

fn put_str(b: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let n = bytes.len().min(u16::MAX as usize);
    b.extend((n as u16).to_le_bytes());
    b.extend(&bytes[..n]);
}

fn photo_payload(asset: &str, p: &Photo) -> Vec<u8> {
    let mut b = vec![1u8];
    put_str(&mut b, asset);
    put_str(&mut b, &p.checksum);
    b.extend(p.taken_at.unwrap_or(i64::MIN).to_le_bytes());
    b.extend(p.width.to_le_bytes());
    b.extend(p.height.to_le_bytes());
    // Only faces that can be read back: one of another length would end the
    // reading there, and every later photo would be lost (audit K015-02).
    let faces: Vec<&StoredFace> = p
        .faces
        .iter()
        .filter(|f| f.embedding.len() == EMBEDDING_DIM)
        .take(u16::MAX as usize)
        .collect();
    b.extend((faces.len() as u16).to_le_bytes());
    for f in faces {
        b.extend(f.id.to_le_bytes());
        for v in [f.x, f.y, f.w, f.h, f.score, f.turn] {
            b.extend(v.to_le_bytes());
        }
        b.push(u8::from(f.good));
        b.extend(f.embedding.iter().map(|v| v.to_le_bytes()[0]));
    }
    b
}

fn fnv(b: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for x in b {
        h ^= u32::from(*x);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn record(payload: &[u8]) -> Vec<u8> {
    let mut r = Vec::with_capacity(payload.len() + 8);
    r.extend((payload.len() as u32).to_le_bytes());
    r.extend(payload);
    r.extend(fnv(payload).to_le_bytes());
    r
}

struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn arr<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut a = [0u8; N];
        a.copy_from_slice(self.take(N)?);
        Some(a)
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.arr()?))
    }
    fn string(&mut self) -> Option<String> {
        let n = usize::from(u16::from_le_bytes(self.arr()?));
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
}

/// Applies one checked payload; `None` for a payload that does not parse
/// (treated like a damaged record).
fn apply(p: &mut Photos, payload: &[u8], rec_len: usize) -> Option<()> {
    let mut c = Cursor(payload);
    match c.take(1)?[0] {
        1 => {
            let asset = c.string()?;
            let checksum = c.string()?;
            let t = i64::from_le_bytes(c.arr()?);
            let width = u32::from_le_bytes(c.arr()?);
            let height = u32::from_le_bytes(c.arr()?);
            let mut faces = Vec::new();
            for _ in 0..u16::from_le_bytes(c.arr()?) {
                let id = u64::from_le_bytes(c.arr()?);
                let (x, y, w, h, score, turn) =
                    (c.f32()?, c.f32()?, c.f32()?, c.f32()?, c.f32()?, c.f32()?);
                let good = match c.take(1)?[0] {
                    0 => false,
                    1 => true,
                    _ => return None,
                };
                let embedding = c
                    .take(EMBEDDING_DIM)?
                    .iter()
                    .map(|v| i8::from_le_bytes([*v]))
                    .collect();
                p.next_face = p.next_face.max(id.checked_add(1)?);
                faces.push(StoredFace {
                    id,
                    x,
                    y,
                    w,
                    h,
                    score,
                    turn,
                    good,
                    embedding,
                });
            }
            if !c.0.is_empty() {
                return None;
            }
            let taken_at = (t != i64::MIN).then_some(t);
            p.sizes.insert(asset.clone(), rec_len);
            p.photos.insert(
                asset,
                Photo {
                    checksum,
                    taken_at,
                    width,
                    height,
                    faces,
                },
            );
        }
        2 => {
            let asset = c.string()?;
            if !c.0.is_empty() {
                return None;
            }
            p.photos.remove(&asset);
            p.sizes.remove(&asset);
        }
        _ => return None,
    }
    Some(())
}

/// Fills `buf`; `false` at the end of the file. Any other failure is an
/// error: taken for the end, the next [`flush`] would cut off all that comes
/// after it (audit K015-01).
fn read_or_end(r: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    match r.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// Reads the file; a missing file is empty. A damaged or cut-short tail is
/// dropped (the next [`flush`] writes over it).
pub fn load(path: &Path) -> Result<Photos, StoreError> {
    let f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Photos::default()),
        Err(e) => return Err(e.into()),
    };
    let mut r = BufReader::new(f);
    let mut head = [0u8; HEADER];
    if !read_or_end(&mut r, &mut head)? {
        return Err(StoreError::Format {
            line: 0,
            reason: "photos file is cut short",
        });
    }
    if &head[..MAGIC.len()] != MAGIC {
        return Err(StoreError::Format {
            line: 0,
            reason: "not a version-2 photos file",
        });
    }
    let mut id = [0u8; 8];
    id.copy_from_slice(&head[MAGIC.len()..]);
    let mut p = Photos {
        next_face: u64::from_le_bytes(id),
        ..Photos::default()
    };
    let mut good_end = HEADER as u64;
    loop {
        let mut len = [0u8; 4];
        if !read_or_end(&mut r, &mut len)? {
            break;
        }
        let n = u32::from_le_bytes(len) as usize;
        if n == 0 || n > MAX_RECORD {
            break;
        }
        let mut payload = vec![0u8; n + 4];
        if !read_or_end(&mut r, &mut payload)? {
            break;
        }
        let mut sum = [0u8; 4];
        sum.copy_from_slice(&payload[n..]);
        payload.truncate(n);
        if fnv(&payload) != u32::from_le_bytes(sum) || apply(&mut p, &payload, n + 8).is_none() {
            break;
        }
        good_end += (n + 8) as u64;
    }
    p.file_bytes = good_end;
    Ok(p)
}

/// Writes the pending changes at the end of the file (over any damaged
/// tail) and flushes them to disk; rewrites the whole file instead when more
/// than half of it would be outdated.
pub fn flush(path: &Path, p: &mut Photos) -> Result<(), StoreError> {
    let would_be = p.file_bytes + p.pending.len() as u64;
    if !path.exists() || p.file_bytes < HEADER as u64 || would_be > 2 * p.live_bytes() + (1 << 20) {
        return rewrite(path, p);
    }
    if p.pending.is_empty() {
        return Ok(());
    }
    let mut f = OpenOptions::new().write(true).open(path)?;
    f.set_len(p.file_bytes)?;
    f.seek(SeekFrom::Start(p.file_bytes))?;
    f.write_all(&p.pending)?;
    f.sync_all()?;
    p.file_bytes += p.pending.len() as u64;
    p.pending.clear();
    Ok(())
}

/// Writes the whole file again, atomically, with mode 0600 (a fresh
/// temporary file, never one left behind).
pub fn rewrite(path: &Path, p: &mut Photos) -> Result<(), StoreError> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let tmp = dir.join(format!(".{}.tmp", name.to_string_lossy()));
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let mut bytes = 0u64;
    let mut sizes = BTreeMap::new();
    {
        let f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        let mut w = io::BufWriter::new(f);
        w.write_all(MAGIC)?;
        w.write_all(&p.next_face.to_le_bytes())?;
        bytes += HEADER as u64;
        for (a, ph) in &p.photos {
            let rec = record(&photo_payload(a, ph));
            w.write_all(&rec)?;
            bytes += rec.len() as u64;
            sizes.insert(a.clone(), rec.len());
        }
        let f = w.into_inner().map_err(io::IntoInnerError::into_error)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    // The new file is there now, whatever the folder's sync says: the next
    // flush must go on at its end, not at the old one's (audit K015-05).
    p.sizes = sizes;
    p.file_bytes = bytes;
    p.pending.clear();
    File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::family::quantise;
    use crate::testutil::Rng;

    fn sample() -> Photos {
        let mut r = Rng::new(9);
        let mut p = Photos::default();
        let (a, b) = (p.new_face_id(), p.new_face_id());
        let face = |id, e: Vec<f32>| StoredFace {
            id,
            x: 1.0,
            y: 2.0,
            w: 30.0,
            h: 40.0,
            score: 0.9,
            turn: 0.1,
            good: true,
            embedding: quantise(&e),
        };
        let faces = vec![face(a, r.unit()), face(b, r.unit())];
        p.put(
            "asset-1",
            Photo {
                checksum: "c1".into(),
                taken_at: Some(1_700_000_000),
                width: 1440,
                height: 1080,
                faces,
            },
        );
        p.put(
            "asset-2",
            Photo {
                checksum: "c2".into(),
                taken_at: None,
                width: 800,
                height: 600,
                faces: vec![],
            },
        );
        p
    }

    fn empty(c: &str) -> Photo {
        Photo {
            checksum: c.into(),
            taken_at: None,
            width: 1,
            height: 1,
            faces: vec![],
        }
    }

    fn temp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("alp-faces-photos-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn appends_survive_reload_and_a_cut_tail_is_dropped() {
        use std::os::unix::fs::PermissionsExt;
        let d = temp("append");
        let path = d.join("photos.log");
        let mut p = sample();
        flush(&path, &mut p).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let first = fs::metadata(&path).unwrap().len();
        // A small change only appends a small record.
        p.remove("asset-2");
        flush(&path, &mut p).unwrap();
        let grew = fs::metadata(&path).unwrap().len() - first;
        assert!(grew < 40, "{grew}");
        assert_eq!(load(&path).unwrap(), p);
        // A power cut half way through the next record: everything before stays.
        p.put("asset-3", empty("c3"));
        let mut bytes = fs::read(&path).unwrap();
        bytes.extend(&p.pending[..p.pending.len() / 2]);
        fs::write(&path, &bytes).unwrap();
        let mut back = load(&path).unwrap();
        assert!(back.get("asset-1").is_some() && back.get("asset-3").is_none());
        // The next flush writes over the damaged tail.
        back.put("asset-4", empty("c4"));
        flush(&path, &mut back).unwrap();
        let again = load(&path).unwrap();
        assert!(again.get("asset-4").is_some());
        assert_eq!(again.len(), 2);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn rewrites_when_mostly_outdated_and_never_reuses_ids() {
        let d = temp("rewrite");
        let path = d.join("photos.log");
        let mut p = sample();
        flush(&path, &mut p).unwrap();
        let first = p.faces()[0].id;
        for i in 0..3000 {
            let ph = Photo {
                checksum: format!("v{i}"),
                ..p.get("asset-1").unwrap().clone()
            };
            p.put("asset-1", ph);
            if i % 100 == 0 {
                flush(&path, &mut p).unwrap();
            }
        }
        flush(&path, &mut p).unwrap();
        assert!(
            fs::metadata(&path).unwrap().len() < 3 * (1 << 20),
            "the file is rewritten, not left to grow"
        );
        let mut back = load(&path).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.forget_faces(&[first]), 1);
        assert!(back.new_face_id() > first + 1, "ids are never reused");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn faces_find_forget_keep_only() {
        let mut p = sample();
        let faces = p.faces();
        assert_eq!(faces.len(), 2);
        assert_eq!(p.find(faces[1].id).unwrap().0, "asset-1");
        assert_eq!(p.asset_of_faces()[&faces[0].id], "asset-1");
        assert_eq!(p.forget_faces(&[faces[0].id]), 1);
        assert_eq!(p.face_count(), 1);
        assert!(p.get("asset-1").is_some(), "the photo stays analysed");
        p.keep_only(&|a| a == "asset-2");
        assert_eq!(p.face_count(), 0);
    }

    #[test]
    fn damaged_header_is_refused() {
        let d = temp("header");
        let path = d.join("photos.log");
        fs::write(&path, b"nonsense here, long enough").unwrap();
        assert!(load(&path).is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn default_path_is_inside_the_encrypted_index() {
        assert!(DEFAULT_PATH.starts_with("/var/lib/alp-index/"));
    }
}
