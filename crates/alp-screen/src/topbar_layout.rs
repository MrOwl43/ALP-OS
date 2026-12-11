// SPDX-License-Identifier: AGPL-3.0-or-later
// crates/alp-screen/src/topbar_layout.rs
//! Pure logic for determining the order of items in the top‑bar.
//! The ordering follows the new requirement: the **home** icon must be the first item,
//! the former top‑left icon must be the second, and the **power** icon must be the last.
//! This module contains no GTK or other UI dependencies – it is a simple pure‑function
//! that can be unit‑tested in isolation.
//
//! The enum is intentionally minimal and can be extended later if more items are added.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopBarItem {
    /// Home icon (leftmost)
    Home,
    /// Former top‑left icon (now the second)
    FormerTopLeft,
    /// Power icon (rightmost)
    Power,
}

/// Returns the default ordering of the top‑bar items.
///
/// The order is:
/// 1. `Home`
/// 2. `FormerTopLeft`
/// 3. `Power`
///
/// This function is pure and deterministic; it can be called from any part of the
/// application that needs to know the layout without importing any UI crates.
pub fn default_topbar_order() -> Vec<TopBarItem> {
    vec![
        TopBarItem::Home,
        TopBarItem::FormerTopLeft,
        TopBarItem::Power,
    ]
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default, unused_mut)]
mod tests {
    use super::*;

    #[test]
    fn order_is_home_first() {
        let order = default_topbar_order();
        assert_eq!(order.first(), Some(&TopBarItem::Home));
    }

    #[test]
    fn order_is_power_last() {
        let order = default_topbar_order();
        assert_eq!(order.last(), Some(&TopBarItem::Power));
    }

    #[test]
    fn order_length_is_three() {
        let order = default_topbar_order();
        assert_eq!(order.len(), 3);
    }

    #[test]
    fn items_in_expected_sequence() {
        let order = default_topbar_order();
        assert_eq!(
            order,
            vec![
                TopBarItem::Home,
                TopBarItem::FormerTopLeft,
                TopBarItem::Power
            ]
        );
    }
}
