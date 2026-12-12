// SPDX-License-Identifier: AGPL-3.0-or-later
//! Module for producing a tile view of phone backup statuses.

#[derive(Debug, Clone, PartialEq)]
pub struct BackupStatus {
    /// Fraction of the backup progress for this phone, in `[0.0, 1.0]`.
    pub overall_fraction: f64,
    /// Key that can be used to look up a headline in the UI.
    pub headline_key: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TileView {
    /// Rows of `(phone headline, progress fraction)`.
    pub rows: Vec<(String, f64)>,
    /// The overall progress fraction across all phones.
    pub overall_fraction: f64,
    /// A headline key that identifies this tile type.
    pub headline_key: String,
}

/// Produce a tile view from a slice of phone backup statuses.
///
/// The function aggregates the provided phone statuses into a
/// `TileView`. If there are no phones, the overall progress is `0.0`.
pub fn phones_tile(phones: &[BackupStatus]) -> TileView {
    let rows = phones
        .iter()
        .map(|p| (p.headline_key.clone(), p.overall_fraction))
        .collect::<Vec<_>>();

    let overall = if phones.is_empty() {
        0.0
    } else {
        let sum = phones.iter().map(|p| p.overall_fraction).sum::<f64>();
        sum / phones.len() as f64
    };

    TileView {
        rows,
        overall_fraction: overall,
        headline_key: "phones".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_0_phones() {
        let tile = phones_tile(&[]);
        assert_eq!(tile.headline_key, "phones");
        assert!(tile.rows.is_empty());
        assert_eq!(tile.overall_fraction, 0.0);
    }

    #[test]
    fn test_1_idle() {
        let phones = vec![BackupStatus {
            overall_fraction: 1.0,
            headline_key: "idle".into(),
        }];
        let tile = phones_tile(&phones);
        assert_eq!(tile.headline_key, "phones");
        assert_eq!(tile.rows, vec![("idle".into(), 1.0)]);
        assert_eq!(tile.overall_fraction, 1.0);
    }

    #[test]
    fn test_3_active() {
        let phones = vec![
            BackupStatus {
                overall_fraction: 0.2,
                headline_key: "phone1".into(),
            },
            BackupStatus {
                overall_fraction: 0.5,
                headline_key: "phone2".into(),
            },
            BackupStatus {
                overall_fraction: 0.8,
                headline_key: "phone3".into(),
            },
        ];
        let tile = phones_tile(&phones);
        assert_eq!(tile.headline_key, "phones");
        assert_eq!(
            tile.rows,
            vec![
                ("phone1".into(), 0.2),
                ("phone2".into(), 0.5),
                ("phone3".into(), 0.8)
            ]
        );
        // (0.2 + 0.5 + 0.8) / 3 = 0.5
        assert_eq!(tile.overall_fraction, 0.5);
    }

    #[test]
    fn test_1_stalled() {
        let phones = vec![BackupStatus {
            overall_fraction: 0.0,
            headline_key: "stalled".into(),
        }];
        let tile = phones_tile(&phones);
        assert_eq!(tile.headline_key, "phones");
        assert_eq!(tile.rows, vec![("stalled".into(), 0.0)]);
        assert_eq!(tile.overall_fraction, 0.0);
    }
}
