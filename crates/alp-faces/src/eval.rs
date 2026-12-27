// SPDX-License-Identifier: AGPL-3.0-or-later
//! Accuracy report for labelled faces (`alp-faces eval`).
//!
//! Two numbers matter for a family archive:
//!
//! 1. **Pairs:** how well the model alone tells "same person" from
//!    "different people" at each similarity threshold.
//! 2. **Family run:** the family confirms the first few faces of every
//!    person, then [`family::organise`] names the rest. Reported: how many
//!    it named right and wrong, how many became questions, and how many
//!    stayed unnamed.

use crate::family::{self, Face, Knowledge, Settings, dot};
use std::collections::BTreeMap;
use std::fmt;

/// One face with the person it really is.
#[derive(Debug, Clone, PartialEq)]
pub struct Labelled {
    pub label: String,
    pub face: Face,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairRow {
    pub threshold: f32,
    /// Share of same-person pairs at or above the threshold.
    pub same_accepted: f32,
    /// Share of different-people pairs at or above the threshold.
    pub different_accepted: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Report {
    pub people: usize,
    pub faces: usize,
    pub good_faces: usize,
    pub pairs: Vec<PairRow>,
    pub confirmed: usize,
    pub named_right: usize,
    pub named_wrong: usize,
    pub asked: usize,
    pub unnamed: usize,
}

/// How many pairs there were, and how many at or above each threshold.
#[derive(Default)]
struct Tally {
    all: u64,
    over: [u64; 6],
}

impl Tally {
    fn share(&self, n: usize) -> f32 {
        if self.all == 0 {
            0.0
        } else {
            self.over[n] as f32 / self.all as f32
        }
    }
}

/// Builds the report. `confirm` faces per person are given to the family
/// layer as confirmations (people with fewer faces are left unconfirmed).
#[must_use]
pub fn evaluate(faces: &[Labelled], confirm: usize, settings: &Settings) -> Report {
    let mut r = Report {
        faces: faces.len(),
        good_faces: faces.iter().filter(|f| f.face.good).count(),
        ..Report::default()
    };
    let mut by_label: BTreeMap<&str, Vec<&Labelled>> = BTreeMap::new();
    for f in faces {
        by_label.entry(&f.label).or_default().push(f);
    }
    r.people = by_label.len();

    // 1. Pairs, counted as they come: there are half as many as the square
    // of the faces, too many to keep (audit K011-03).
    let steps: [f32; 6] = std::array::from_fn(|n| (n + 2) as f32 / 10.0);
    let (mut same, mut diff) = (Tally::default(), Tally::default());
    for (i, a) in faces.iter().enumerate() {
        for b in &faces[i + 1..] {
            let s = dot(&a.face.embedding, &b.face.embedding);
            let t = if a.label == b.label {
                &mut same
            } else {
                &mut diff
            };
            t.all += 1;
            for (n, step) in t.over.iter_mut().zip(steps) {
                *n += u64::from(s >= step);
            }
        }
    }
    for (n, t) in steps.into_iter().enumerate() {
        r.pairs.push(PairRow {
            threshold: t,
            same_accepted: same.share(n),
            different_accepted: diff.share(n),
        });
    }

    // 2. Family run.
    let mut k = Knowledge::default();
    let mut person_of: BTreeMap<&str, family::PersonId> = BTreeMap::new();
    let mut truth: BTreeMap<family::FaceId, &str> = BTreeMap::new();
    for (label, list) in &by_label {
        for f in list.iter() {
            truth.insert(f.face.id, label);
        }
        if list.len() > confirm && confirm > 0 {
            let p = k.new_person(label);
            person_of.insert(label, p);
            for f in list.iter().take(confirm) {
                // `new_person` just made `p`, so this cannot fail.
                let _ = k.confirm(f.face.id, p);
                r.confirmed += 1;
            }
        }
    }
    let plain: Vec<Face> = faces.iter().map(|f| f.face.clone()).collect();
    let out = family::organise(&plain, &k, settings);
    for (face, a) in &out.assigned {
        if a.reason == family::Reason::Confirmed {
            continue;
        }
        let right = truth.get(face).and_then(|l| person_of.get(l)) == Some(&a.person);
        if right {
            r.named_right += 1
        } else {
            r.named_wrong += 1
        }
    }
    r.asked = out.questions.iter().map(|q| q.faces.len()).sum();
    r.unnamed = out.unassigned.len() + out.groups.iter().map(Vec::len).sum::<usize>();
    r
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "people {}  faces {}  good faces {}",
            self.people, self.faces, self.good_faces
        )?;
        writeln!(
            f,
            "threshold  same-person pairs accepted  different-people pairs accepted"
        )?;
        for p in &self.pairs {
            writeln!(
                f,
                "{:>9.2}  {:>26.1}%  {:>31.2}%",
                p.threshold,
                p.same_accepted * 100.0,
                p.different_accepted * 100.0
            )?;
        }
        let named = self.named_right + self.named_wrong;
        let precision = if named == 0 {
            0.0
        } else {
            self.named_right as f32 * 100.0 / named as f32
        };
        writeln!(
            f,
            "family run: confirmed {}  named right {}  named wrong {}  ({precision:.1}% right)  questions {}  unnamed {}",
            self.confirmed, self.named_right, self.named_wrong, self.asked, self.unnamed
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::family::quantise;
    use crate::testutil::{Rng, noisy};

    #[test]
    fn report_counts_right_and_wrong() {
        let mut r = Rng::new(5);
        let bases: Vec<Vec<f32>> = (0..3).map(|_| r.unit()).collect();
        let mut faces = Vec::new();
        let mut id = 0;
        for (n, b) in bases.iter().enumerate() {
            for _ in 0..8 {
                faces.push(Labelled {
                    label: format!("p{n}"),
                    face: Face {
                        id,
                        photo: id,
                        taken_at: None,
                        good: true,
                        embedding: quantise(&noisy(&mut r, b, 0.6)),
                    },
                });
                id += 1;
            }
        }
        let rep = evaluate(&faces, 3, &Settings::default());
        assert_eq!((rep.people, rep.faces, rep.confirmed), (3, 24, 9));
        assert_eq!(
            rep.named_right + rep.named_wrong + rep.asked + rep.unnamed,
            15
        );
        assert!(rep.named_right >= 12, "{rep}");
        assert_eq!(rep.named_wrong, 0, "{rep}");
        let p5 = rep
            .pairs
            .iter()
            .find(|p| (p.threshold - 0.5).abs() < 1e-6)
            .unwrap();
        assert!(p5.same_accepted > 0.5 && p5.different_accepted < 0.01);
        assert!(rep.to_string().contains("family run"));
    }
}
