// SPDX-License-Identifier: AGPL-3.0-or-later
//! Made-up embeddings for tests. These are random vectors, not faces: they
//! test the family layer's rules, not any model's accuracy.

use crate::model::EMBEDDING_DIM;

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> f32 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let v = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40;
        v as f32 / (1u64 << 24) as f32
    }

    /// A random direction (roughly Gaussian per coordinate), unit length.
    pub fn unit(&mut self) -> Vec<f32> {
        let v: Vec<f32> = (0..EMBEDDING_DIM)
            .map(|_| (0..4).map(|_| self.next()).sum::<f32>() - 2.0)
            .collect();
        unit(&v)
    }
}

fn unit(v: &[f32]) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.iter().map(|x| x / n).collect()
}

/// `base` plus `noise` times a random direction, unit length. Two samples
/// of one base have a similarity of about 1 / (1 + noise^2).
pub fn noisy(r: &mut Rng, base: &[f32], noise: f32) -> Vec<f32> {
    let d = r.unit();
    let v: Vec<f32> = base.iter().zip(&d).map(|(b, x)| b + noise * x).collect();
    unit(&v)
}
