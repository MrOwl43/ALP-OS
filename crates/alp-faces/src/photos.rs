// SPDX-License-Identifier: AGPL-3.0-or-later
//! The faces found in each photo, with their embeddings (ADR 0052).
//!
//! One binary file in the encrypted index, next to `knowledge.txt`, written
//! atomically with mode 0600 like it ([`crate::store`]). Embeddings describe
//! faces, so they are as sensitive as the photos: they never leave the box
//! and are deleted with the person or when face recognition is turned off.
//!
//! Format (little-endian): `ALPFACES1\n`, next face id (u64), photo count
//! (u32), then per photo: id length (u16) and UTF-8 id (the photo service's
//! asset id), checksum length (u16) and text, taken-at seconds (i64, `i64::MIN` when unknown), width and
//! height (u32), face count (u16), and per face: id (u64), x, y, w, h,
//! score, turn (f32), good (u8), then 512 f32.

use crate::family::{Face, FaceId};
use crate::model::EMBEDDING_DIM;
use crate::store::StoreError;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const MAGIC: &[u8] = b"ALPFACES1\n";

/// Where the file lives on the box (inside the encrypted index).
pub const DEFAULT_PATH: &str = "/var/lib/alp-index/alp/faces/photos.bin";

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
    pub embedding: Vec<f32>,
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

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Photos {
    /// By the photo service's asset id. A photo with no faces is kept too,
    /// so it is not analysed again.
    pub photos: BTreeMap<String, Photo>,
    next_face: FaceId,
}

impl Photos {
    /// A new, never reused face id.
    pub fn new_face_id(&mut self) -> FaceId {
        self.next_face = self.next_face.max(1);
        let id = self.next_face;
        self.next_face += 1;
        id
    }

    /// Every face as the family layer wants it. Photo numbers are given in
    /// asset id order.
    #[must_use]
    pub fn faces(&self) -> Vec<Face> {
        let mut out = Vec::new();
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

    /// Where a face is: its asset id and stored face.
    #[must_use]
    pub fn find(&self, face: FaceId) -> Option<(&str, &Photo, &StoredFace)> {
        self.photos.iter().find_map(|(a, p)| {
            p.faces
                .iter()
                .find(|f| f.id == face)
                .map(|f| (a.as_str(), p, f))
        })
    }

    /// Forgets the faces with these ids (their photos stay analysed, so
    /// they are not found again).
    pub fn forget_faces(&mut self, ids: &[FaceId]) -> usize {
        let mut n = 0;
        for p in self.photos.values_mut() {
            let before = p.faces.len();
            p.faces.retain(|f| !ids.contains(&f.id));
            n += before - p.faces.len();
        }
        n
    }

    /// Photos the photo service no longer has are dropped with their faces.
    pub fn keep_only(&mut self, assets: &dyn Fn(&str) -> bool) {
        self.photos.retain(|a, _| assets(a));
    }
}

#[must_use]
pub fn encode(p: &Photos) -> Vec<u8> {
    let mut b = MAGIC.to_vec();
    b.extend(p.next_face.to_le_bytes());
    b.extend((p.photos.len() as u32).to_le_bytes());
    for (id, ph) in &p.photos {
        b.extend((id.len() as u16).to_le_bytes());
        b.extend(id.as_bytes());
        b.extend((ph.checksum.len() as u16).to_le_bytes());
        b.extend(ph.checksum.as_bytes());
        b.extend(ph.taken_at.unwrap_or(i64::MIN).to_le_bytes());
        b.extend(ph.width.to_le_bytes());
        b.extend(ph.height.to_le_bytes());
        b.extend((ph.faces.len() as u16).to_le_bytes());
        for f in &ph.faces {
            b.extend(f.id.to_le_bytes());
            for v in [f.x, f.y, f.w, f.h, f.score, f.turn] {
                b.extend(v.to_le_bytes());
            }
            b.push(u8::from(f.good));
            for v in &f.embedding {
                b.extend(v.to_le_bytes());
            }
        }
    }
    b
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], StoreError> {
        if self.0.len() < n {
            return Err(StoreError::Format {
                line: 0,
                reason: "photos file is cut short",
            });
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn arr<const N: usize>(&mut self) -> Result<[u8; N], StoreError> {
        let mut a = [0u8; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }
    fn f32(&mut self) -> Result<f32, StoreError> {
        Ok(f32::from_le_bytes(self.arr()?))
    }
}

pub fn decode(bytes: &[u8]) -> Result<Photos, StoreError> {
    let bad = |reason| StoreError::Format { line: 0, reason };
    let mut r = Reader(bytes);
    if r.take(MAGIC.len())? != MAGIC {
        return Err(bad("not a version-1 photos file"));
    }
    let mut p = Photos {
        next_face: u64::from_le_bytes(r.arr()?),
        ..Photos::default()
    };
    let mut max_face = 0;
    for _ in 0..u32::from_le_bytes(r.arr()?) {
        let n = usize::from(u16::from_le_bytes(r.arr()?));
        let id = String::from_utf8(r.take(n)?.to_vec()).map_err(|_| bad("photo id is not text"))?;
        let n = usize::from(u16::from_le_bytes(r.arr()?));
        let checksum =
            String::from_utf8(r.take(n)?.to_vec()).map_err(|_| bad("checksum is not text"))?;
        let t = i64::from_le_bytes(r.arr()?);
        let width = u32::from_le_bytes(r.arr()?);
        let height = u32::from_le_bytes(r.arr()?);
        let mut faces = Vec::new();
        for _ in 0..u16::from_le_bytes(r.arr()?) {
            let fid = u64::from_le_bytes(r.arr()?);
            let (x, y, w, h, score, turn) =
                (r.f32()?, r.f32()?, r.f32()?, r.f32()?, r.f32()?, r.f32()?);
            let good = match r.take(1)?[0] {
                0 => false,
                1 => true,
                _ => return Err(bad("bad good flag")),
            };
            let mut embedding = Vec::with_capacity(EMBEDDING_DIM);
            for _ in 0..EMBEDDING_DIM {
                embedding.push(r.f32()?);
            }
            max_face = max_face.max(fid);
            faces.push(StoredFace {
                id: fid,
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
        let taken_at = (t != i64::MIN).then_some(t);
        p.photos.insert(
            id,
            Photo {
                checksum,
                taken_at,
                width,
                height,
                faces,
            },
        );
    }
    if !r.0.is_empty() {
        return Err(bad("photos file has extra bytes"));
    }
    p.next_face = p.next_face.max(max_face + 1);
    Ok(p)
}

/// Loads the file; a missing file is empty.
pub fn load(path: &Path) -> Result<Photos, StoreError> {
    match fs::read(path) {
        Ok(b) => decode(&b),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Photos::default()),
        Err(e) => Err(e.into()),
    }
}

/// Saves atomically with mode 0600, like [`crate::store::save`].
pub fn save(path: &Path, p: &Photos) -> Result<(), StoreError> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let tmp = dir.join(format!(".{}.tmp", name.to_string_lossy()));
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(&encode(p))?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Rng;

    fn sample() -> Photos {
        let mut r = Rng::new(9);
        let mut p = Photos::default();
        let a = p.new_face_id();
        let b = p.new_face_id();
        let face = |id, e: Vec<f32>| StoredFace {
            id,
            x: 1.0,
            y: 2.0,
            w: 30.0,
            h: 40.0,
            score: 0.9,
            turn: 0.1,
            good: true,
            embedding: e,
        };
        p.photos.insert(
            "asset-1".into(),
            Photo {
                checksum: "c1".into(),
                taken_at: Some(1_700_000_000),
                width: 1440,
                height: 1080,
                faces: vec![face(a, r.unit()), face(b, r.unit())],
            },
        );
        p.photos.insert(
            "asset-2".into(),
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

    #[test]
    fn round_trip_and_damage() {
        let p = sample();
        let bytes = encode(&p);
        assert_eq!(decode(&bytes).unwrap(), p);
        assert!(decode(&bytes[..bytes.len() - 1]).is_err());
        assert!(decode(b"nonsense").is_err());
        let mut extra = bytes.clone();
        extra.push(0);
        assert!(decode(&extra).is_err());
    }

    #[test]
    fn faces_find_and_forget() {
        let mut p = sample();
        let faces = p.faces();
        assert_eq!(faces.len(), 2);
        assert_eq!(faces[0].photo, faces[1].photo);
        assert_eq!(p.find(faces[1].id).unwrap().0, "asset-1");
        assert_eq!(p.forget_faces(&[faces[0].id]), 1);
        assert_eq!(p.faces().len(), 1);
        assert!(p.photos.contains_key("asset-1"), "the photo stays analysed");
        p.keep_only(&|a| a == "asset-2");
        assert!(p.faces().is_empty());
        // Ids are never reused.
        assert!(p.new_face_id() > faces[1].id);
    }

    #[test]
    fn save_and_load_with_owner_only_mode() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("alp-faces-photos-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let path = d.join("photos.bin");
        assert_eq!(load(&path).unwrap(), Photos::default());
        save(&path, &sample()).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(load(&path).unwrap(), sample());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn default_path_is_inside_the_encrypted_index() {
        assert!(DEFAULT_PATH.starts_with("/var/lib/alp-index/"));
    }
}
