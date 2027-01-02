// SPDX-License-Identifier: AGPL-3.0-or-later
//! A list of disks for the tests, as alpd sends it.

use serde_json::Value;

use crate::model::install::Disk;

/// A sample (alp-installer's home fixture: Windows SSD inside, empty and
/// full hard disks, the start stick, an old archive), for the tests.
pub fn sample() -> Vec<Disk> {
    crate::model::install::disks(&sample_state())
}

/// The same as `install/disks` answers it.
pub fn sample_state() -> Value {
    let wiz = serde_json::json!(["popup", "stop", "last_chance"]);
    let live = serde_json::json!(["live_stick_only", "popup", "stop", "last_chance"]);
    serde_json::json!({"disks": [
        {"name": "nvme0n1", "internal": true, "model": "Internal disk", "kind": "ssd", "size": "512 GB", "size_bytes": 512110190592u64,
         "plugged": "1",
         "usable": false, "contents": [], "offers": {
            "full_system": {"show": "pick", "group": "disks", "caution": "windows",
                "actions": [{"do": "delete", "loss": "windows", "confirm": wiz}]},
            "full_archive": {"show": "pick", "group": "disks", "caution": "windows",
                "actions": [{"do": "delete", "loss": "windows", "confirm": wiz}]},
            "live_archive": {"show": "pick", "group": "disks", "caution": "windows",
                "actions": [{"do": "delete", "loss": "windows", "confirm": live}]},
            "portable": {"show": "pick", "group": "disks", "caution": "windows",
                "actions": [{"do": "folder"}]},
            "restore": {"show": "hidden"}}},
        {"name": "sda", "internal": false, "model": "Toshiba Canvio", "kind": "hdd", "size": "1 TB", "size_bytes": 1000204886016u64,
         "plugged": "2",
         "usable": true, "roles": ["system", "data"], "contents": [], "offers": {
            "full_system": {"show": "pick", "group": "disks", "actions": [{"do": "use"}]},
            "full_archive": {"show": "pick", "group": "disks", "actions": [{"do": "use"}]},
            "live_archive": {"show": "pick", "group": "disks", "actions": [{"do": "use"}]},
            "restore": {"show": "hidden"}}},
        {"name": "sdb", "internal": false, "model": "WD Elements", "kind": "hdd", "size": "4 TB", "size_bytes": 4000787030016u64,
         "plugged": "3",
         "usable": true, "roles": ["data"], "contents": ["ntfs \"Photos\" (4000 GB)"], "offers": {
            "full_archive": {"show": "pick", "group": "disks",
                "actions": [{"do": "delete", "loss": "files", "confirm": wiz}]},
            "portable": {"show": "pick", "group": "disks", "actions": [{"do": "folder"}]}}},
        {"name": "sdc", "internal": false, "model": "SanDisk", "kind": "usb", "size": "32 GB", "size_bytes": 32017047552u64,
         "plugged": "4",
         "usable": false, "contents": [], "offers": {
            "full_system": {"show": "locked", "why": "start_stick"},
            "full_archive": {"show": "locked", "why": "start_stick"}}},
        {"name": "sdd", "internal": false, "model": "Seagate Backup", "kind": "hdd", "size": "2 TB", "size_bytes": 2000398934016u64,
         "plugged": "5",
         "usable": false, "reopenable": true, "contents": [], "offers": {
            "full_archive": {"show": "pick", "group": "old_archives",
                "actions": [{"do": "restore"}, {"do": "destroy", "confirm": wiz}]},
            "restore": {"show": "pick", "group": "old_archives",
                "actions": [{"do": "restore"}]}}}
    ]})
}
