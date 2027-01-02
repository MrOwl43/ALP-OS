// SPDX-License-Identifier: AGPL-3.0-or-later
//! Disk discovery for the installer and `alpd` (ADR 0028, plan
//! `docs/plans/0.2.8-installer.md`): every connected disk, with the roles it
//! can take or the one plain reason it cannot be used.
//!
//! Pure functions over the output of
//! `lsblk --json --bytes --tree --output` and [`LIST_COLUMNS`]
//! and, for a partition lsblk could not name, `blkid -p -o export`. Nothing
//! here touches a disk; the caller runs the commands.
//!
//! A disk that holds an operating system is never usable in 0.2.8.
//! Partition type GUIDs are from the util-linux 2.39.3 libfdisk table and
//! `systemd-id128 show` (systemd 255), not typed from memory (plan,
//! "Verification status").

use serde_json::Value;

use crate::{HwError, Result};

/// The disk list could not be read (stream D range, `errors/catalog.toml`).
pub const CODE_DISK_LIST: &str = "ALP-INST-400";
/// ESP label of a system disk while the installer writes it: partitioning
/// creates it (image/install-layout/system/10-esp.conf), the last install
/// step renames it `esp` (crates/alp-installer exec.rs).
pub const UNFINISHED_LABEL: &str = "alp-installing";

// ------------------------------------------------------------ GPT types
// Upper case, as normalised by the parser.

const ESP: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
const BIOS_BOOT: &str = "21686148-6449-6E6F-744E-656564454649";
const MS_RESERVED: &str = "E3C9E316-0B5C-4DB8-817D-F92DF00215AE";
const WIN_RECOVERY: &str = "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC";
const LINUX_GENERIC: &str = "0FC63DAF-8483-4772-8E79-3D69D8477DE4";

/// Linux system partitions: root, `/usr` and their verity partitions for
/// the architectures a PC disk realistically comes from (x86, x86-64, ARM,
/// ARM-64, RISC-V-64), plus extended boot, swap, home, server data,
/// variable data, temporary data and user home.
const LINUX_SYSTEM: &[&str] = &[
    // root
    "44479540-F297-41B2-9AF7-D131D5F0458A",
    "4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709",
    "69DAD710-2CE4-4E3C-B16C-21A1D49ABED3",
    "B921B045-1DF0-41C3-AF44-4C6F280D3FAE",
    "72EC70A6-CF74-40E6-BD49-4BDA08E8F224",
    // /usr
    "75250D76-8CC6-458E-BD66-BD47CC81A812",
    "8484680C-9521-48C6-9C11-B0720656F69E",
    "7D0359A3-02B3-4F0A-865C-654403E70625",
    "B0E01050-EE5F-4390-949A-9101B17104E9",
    "BEAEC34B-8442-439B-A40B-984381ED097D",
    // root verity
    "D13C5D3B-B5D1-422A-B29F-9454FDC89D76",
    "2C7357ED-EBD2-46D9-AEC1-23D437EC2BF5",
    "7386CDF2-203C-47A9-A498-F2ECCE45A2D6",
    "DF3300CE-D69F-4C92-978C-9BFB0F38D820",
    "B6ED5582-440B-4209-B8DA-5FF7C419EA3D",
    // /usr verity
    "8F461B0D-14EE-4E81-9AA9-049B6FB97ABD",
    "77FF5F63-E7B6-4633-ACF4-1565B864C0E6",
    "C215D751-7BCD-4649-BE90-6627490A4C05",
    "6E11A4E7-FBCA-4DED-B9E9-E1A512BB664E",
    "8F1056BE-9B05-47C4-81D6-BE53128E5B54",
    // extended boot, swap, home, server data, variable data, temporary data, user home
    "BC13C2FF-59E6-4262-A352-B275FD6F7172",
    "0657FD6D-A4AB-43C4-84E5-0933C84B4F4F",
    "933AC7E1-2EB4-4F13-B844-0E14E2AEF915",
    "3B8F8425-20E0-4F3B-907F-1A25A76F98E8",
    "4D21B016-B534-45C2-A9FB-5C16E091FD2D",
    "7EC6F557-3BC5-4ACA-B293-16EF5DF639D1",
    "773F91EF-66D4-49B5-BD83-D683BF40AD16",
];

const APPLE_SYSTEM: &[&str] = &[
    "48465300-0000-11AA-AA11-00306543ECAC", // HFS/HFS+
    "7C3457EF-0000-11AA-AA11-00306543ECAC", // APFS
    "55465300-0000-11AA-AA11-00306543ECAC", // Apple UFS
    "426F6F74-0000-11AA-AA11-00306543ECAC", // Apple boot
    "4C616265-6C00-11AA-AA11-00306543ECAC", // Apple label
    "5265636F-7665-11AA-AA11-00306543ECAC", // Apple TV recovery
    "53746F72-6167-11AA-AA11-00306543ECAC", // Apple Core storage
    "69646961-6700-11AA-AA11-00306543ECAC", // Apple Silicon boot
    "52637672-7900-11AA-AA11-00306543ECAC", // Apple Silicon recovery
];

const CHROMEOS_SYSTEM: &[&str] = &[
    "FE3A2A5D-4F32-41A7-B725-ACCC3285A309", // kernel
    "3CB8E202-3B7E-47DD-8A3C-7FF2A13CFCEC", // root fs
];

/// Boot, root, swap and file system partitions of other systems (BSDs,
/// Solaris, Haiku, QNX).
const OTHER_SYSTEM: &[&str] = &[
    "83BD6B9D-7F41-11DC-BE0B-001560B84F0F", // FreeBSD boot
    "516E7CB4-6ECF-11D6-8FF8-00022D09712B", // FreeBSD data
    "516E7CB5-6ECF-11D6-8FF8-00022D09712B", // FreeBSD swap
    "516E7CB6-6ECF-11D6-8FF8-00022D09712B", // FreeBSD UFS
    "516E7CBA-6ECF-11D6-8FF8-00022D09712B", // FreeBSD ZFS
    "49F48D32-B10E-11DC-B99B-0019D1879648", // NetBSD swap
    "49F48D5A-B10E-11DC-B99B-0019D1879648", // NetBSD FFS
    "49F48D82-B10E-11DC-B99B-0019D1879648", // NetBSD LFS
    "824CC7A0-36A8-11E3-890A-952519AD3F61", // OpenBSD data
    "85D5E45E-237C-11E1-B4B3-E89A8F7FC3A7", // MidnightBSD boot
    "85D5E45A-237C-11E1-B4B3-E89A8F7FC3A7", // MidnightBSD data
    "0394EF8B-237E-11E1-B4B3-E89A8F7FC3A7", // MidnightBSD UFS
    "9D94CE7C-1CA5-11DC-8817-01301BB8A9F5", // DragonFlyBSD UFS1
    "6A82CB45-1DD2-11B2-99A6-080020736631", // Solaris boot
    "6A85CF4D-1DD2-11B2-99A6-080020736631", // Solaris root
    "6A87C46F-1DD2-11B2-99A6-080020736631", // Solaris swap
    "42465331-3BA3-10F1-802A-4861696B7521", // Haiku BFS
    "CEF5A9AD-73BC-4601-89F3-CDEEEEE321A1", // QNX6
];

/// Members of disk groups that another system assembles.
const GROUP_TYPES: &[&str] = &[
    "A19D880F-05FC-4D3B-A006-743F0F84911E", // Linux RAID
    "E6D6D379-F507-44C2-A23C-238F2A3DF928", // Linux LVM
    "5808C8AA-7E8F-42E0-85D2-E1E90434CFB3", // Microsoft LDM metadata
    "AF9B60A0-1431-4F62-BC68-3311714A69AD", // Microsoft LDM data
    "E75CAF8F-F680-4CEE-AFA3-B001E56EFC2D", // Microsoft Storage Spaces
    "52414944-0000-11AA-AA11-00306543ECAC", // Apple RAID
    "52414944-5F4F-11AA-AA11-00306543ECAC", // Apple RAID offline
    "516E7CB8-6ECF-11D6-8FF8-00022D09712B", // FreeBSD Vinum
    "4FBD7E29-9D25-41B8-AFD0-062C0CEFF05D", // Ceph OSD
    "4FBD7E29-9D25-41B8-AFD0-5EC00CEFF05D", // Ceph crypt OSD
    "AA31E02A-400F-11DB-9590-000C2911D1B8", // VMware VMFS
];

/// MBR flag byte of a bootable (active) partition.
const MBR_BOOT_FLAG: &str = "0x80";

// --------------------------------------------------------------- facts

/// How a disk is connected, for display and for the system-disk rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Sata,
    Nvme,
    Usb,
    /// Memory card in the computer's own reader ([`Context::sd_cards`]).
    Mmc,
    /// Built-in eMMC memory, soldered on the board (cheap laptops and mini
    /// PCs keep Windows there): an internal disk. Also any `mmcblk` disk the
    /// kernel does not call an SD card (ADR 0069).
    Emmc,
    Virtio,
    Other,
}

/// The type of a partition, as the partition table names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartType {
    /// GPT type GUID, upper case.
    Gpt(String),
    /// MBR type byte.
    Mbr(u8),
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partition {
    /// Kernel name, e.g. `nvme0n1p3`.
    pub name: String,
    pub size_bytes: u64,
    pub part_type: PartType,
    /// GPT partition label (`PARTLABEL`); empty when none.
    pub label: String,
    /// GPT partition UUID (`PARTUUID`), lower case; empty when none.
    pub partuuid: String,
    /// File system or signature found inside (`FSTYPE`); empty when unknown.
    pub fstype: String,
    /// File system label (`LABEL`); empty when none.
    pub fs_label: String,
    /// The file system's own number (`UUID`; empty: not given). Every disk
    /// of one Btrfs archive has the same.
    pub fs_uuid: String,
    /// MBR active flag.
    pub boot_flag: bool,
    /// The partition or anything opened on top of it is mounted.
    pub mounted: bool,
    /// What a read-only look inside found ([`discover_looked`]); `None`:
    /// not looked at, or the look failed (then it counts as files).
    pub look: Option<Look>,
    /// An unencrypted archive part: how many disks the archive has, as it
    /// says itself ([`super::archive_share::count_disks`]); `None`: not read.
    pub archive_disks: Option<u64>,
}

/// What a read-only look inside one partition's file system found
/// (field report 0.3.1: a disk formatted in Windows but holding no files
/// was treated as a Windows disk with files).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Nothing but what a freshly formatted file system holds.
    Empty,
    /// Files, but no operating system.
    Files,
    /// Windows installed there (`Windows\System32`).
    Windows,
    /// Another installed system (`os-release`).
    Linux,
}

/// File systems the read-only look may open.
pub const LOOKABLE: [&str; 4] = ["ntfs", "exfat", "vfat", "ext4"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    /// Kernel name, e.g. `sda` (`/dev/<name>`).
    pub name: String,
    /// Model for display; "Unknown disk" when the disk does not say.
    pub model: String,
    pub size_bytes: u64,
    pub transport: Transport,
    /// Removable medium or hot-pluggable bus.
    pub removable: bool,
    /// The medium itself can be taken out, by the disk's own answer: a USB
    /// stick or a card, never a USB hard disk or SSD (those only sit on a
    /// hot-pluggable bus).
    pub medium_out: bool,
    /// The kernel's number of this plug-in (`DISK-SEQ`): another one for a
    /// disk swapped under the same name, also one of the same model and
    /// size. Empty when the kernel does not say.
    pub plugged: String,
    /// The last four characters of its serial number, as on its label: for
    /// telling two equal disks apart. Never the whole number.
    pub serial_end: String,
    pub rotational: bool,
    pub read_only: bool,
    /// `gpt`, `dos`, ...; empty when the disk has no partition table.
    pub table: String,
    /// Signature on the whole disk (no partition table), e.g. `iso9660`.
    pub fstype: String,
    pub fs_label: String,
    pub partitions: Vec<Partition>,
    /// The disk, a partition or anything opened on top is mounted, or
    /// something else uses it now ([`Ours`]).
    pub mounted: bool,
    /// Holds a part of the archive this system has on record ([`Ours`]).
    pub own_archive: bool,
}

impl Disk {
    /// Partitions whose contents lsblk could not name: the caller may run
    /// `blkid -p -o export /dev/<name>` on them and pass the result to
    /// [`Partition::fill_from_blkid`]. (That wakes the disk; lsblk does not.)
    pub fn partitions_to_probe(&self) -> Vec<&str> {
        self.partitions
            .iter()
            .filter(|p| p.fstype.is_empty())
            .map(|p| p.name.as_str())
            .collect()
    }

    /// What the disk is, for the first word on its row (owner 2026-11-25):
    /// `usb` (USB or removable), `card` (memory card), `hdd` (spinning,
    /// the kernel's rotational flag) or `ssd` (anything else that stays in).
    pub fn kind(&self) -> &'static str {
        match self.transport {
            Transport::Mmc => "card",
            Transport::Usb => "usb",
            Transport::Emmc => "ssd",
            _ if self.removable => "usb",
            _ if self.rotational => "hdd",
            _ => "ssd",
        }
    }

    /// Recommended for the archive's long-term copy: only hard disks. SSDs
    /// can lose data when left unpowered for long, and USB sticks and cards
    /// are not made for years of storage (they can be a second backup
    /// later). A recommendation only: any usable disk can still be chosen.
    pub fn long_term(&self) -> bool {
        self.kind() == "hdd"
    }

    /// Stays in the computer: not USB, not a memory card, not removable.
    /// eMMC always does (lsblk before util-linux 2.41 calls it hot-pluggable).
    pub fn is_internal(&self) -> bool {
        match self.transport {
            Transport::Emmc => true,
            Transport::Usb | Transport::Mmc => false,
            _ => !self.removable,
        }
    }
}

/// `smartctl` arguments that ask a disk what it is, never waking one that
/// sleeps. `sat`: through the ATA translation, for a USB adapter that
/// smartctl does not know.
pub fn medium_probe_args(name: &str, sat: bool) -> Vec<String> {
    let mut a = vec!["-j", "-i", "-n", "standby"];
    if sat {
        a.extend(["-d", "sat"]);
    }
    let mut a: Vec<String> = a.into_iter().map(str::to_string).collect();
    a.push(format!("/dev/{name}"));
    a
}

/// What a USB disk is, by its own answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbDrive {
    Ssd,
    Turning,
    /// A hard disk or an SSD that does not say which.
    Either,
}

/// What `smartctl -j -i` says. `None`: no hard disk or SSD answered. A USB
/// stick and a card reader know neither ATA nor NVMe.
/// An ATA disk gives its turning speed, 0 for an SSD; NVMe has no turning
/// ones. The 0 of a SCSI answer may also mean "not reported" (smartmontools
/// 7.4, scsiprint.cpp), so that one is no answer.
pub fn usb_drive(json: &str) -> Option<UsbDrive> {
    let v: Value = serde_json::from_str(json).ok()?;
    // The protocol alone is only how it was asked.
    let named = v["model_name"]
        .as_str()
        .is_some_and(|m| !m.trim().is_empty());
    match v["device"]["protocol"].as_str()? {
        "NVMe" => named.then_some(UsbDrive::Ssd),
        "ATA" => match v["rotation_rate"].as_u64() {
            Some(0) => Some(UsbDrive::Ssd),
            Some(_) => Some(UsbDrive::Turning),
            None => named.then_some(UsbDrive::Either),
        },
        _ => None,
    }
}

/// Is there an SSD in a USB disk? The disk's own answer counts first. Else
/// the kernel's flag, but only its "does not turn": most USB adapters say
/// nothing and the kernel then calls every disk turning (that is how an SSD
/// was shown as a hard disk, field report 0.3.6). Else the name.
pub fn usb_ssd(answer: Option<UsbDrive>, rotational: bool, model: &str) -> bool {
    match answer {
        Some(UsbDrive::Ssd) => true,
        Some(UsbDrive::Turning) => false,
        Some(UsbDrive::Either) | None => {
            let m = model.to_ascii_uppercase();
            !rotational || m.contains("SSD") || m.contains("NVME")
        }
    }
}

/// `KEY=value` lines of `blkid -o export`.
pub fn parse_blkid_export(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

impl Disk {
    /// No partition and no whole-disk file system, as far as lsblk knows.
    pub fn looks_empty(&self) -> bool {
        self.partitions.is_empty() && self.fstype.is_empty()
    }

    /// Takes the whole-disk signatures from `wipefs --no-act --json`: a
    /// partition table (`gpt`, `dos`, `PMBR`) sets `table`, anything else
    /// sets the file system (with its label). False when the text is not
    /// wipefs' JSON. Never overwrites what lsblk found.
    pub fn fill_from_wipefs(&mut self, json: &str) -> bool {
        let Ok(v) = serde_json::from_str::<Value>(json) else {
            return false;
        };
        let Some(list) = v["signatures"].as_array() else {
            return false;
        };
        for sig in list {
            let t = sig["type"].as_str().unwrap_or("").trim();
            match t {
                "gpt" | "dos" | "PMBR" => {
                    if self.table.is_empty() {
                        self.table = if t == "PMBR" { "gpt" } else { t }.into();
                    }
                }
                // Several signatures (a new use of an old disk): one that
                // makes the disk part of a group, or encrypted, is never
                // hidden behind the others.
                _ if self.fstype.is_empty()
                    || (is_group_fstype(t) && !is_group_fstype(&self.fstype))
                    || (t == LUKS && self.fstype != LUKS && !is_group_fstype(&self.fstype)) =>
                {
                    self.fstype = if t.is_empty() {
                        UNREAD.into()
                    } else {
                        t.into()
                    };
                    self.fs_label = sig["label"].as_str().unwrap_or("").to_string();
                }
                _ => {}
            }
        }
        true
    }
}

impl Partition {
    /// The signatures `wipefs --no-act --json` found on this partition;
    /// `false`: the answer is not a list.
    fn fill_from_wipefs(&mut self, json: &str) -> bool {
        let Ok(v) = serde_json::from_str::<Value>(json) else {
            return false;
        };
        let Some(list) = v["signatures"].as_array() else {
            return false;
        };
        let kind = |s: &Value| s["type"].as_str().unwrap_or("").trim().to_string();
        // Encryption, or a part of a group, is never hidden by another one.
        let sig = list
            .iter()
            .find(|s| kind(s) == LUKS || is_group_fstype(&kind(s)))
            .or_else(|| list.first());
        if let Some(sig) = sig {
            let t = kind(sig);
            self.fstype = if t.is_empty() { UNREAD.into() } else { t };
            self.fs_label = sig["label"].as_str().unwrap_or("").to_string();
        }
        true
    }

    fn is_uuid(&self, uuid: &str) -> bool {
        !self.partuuid.is_empty() && self.partuuid.eq_ignore_ascii_case(uuid)
    }

    /// May be looked at read-only: a file system ALP-OS can open, not in
    /// use and not part of a group.
    pub fn may_look(&self) -> bool {
        LOOKABLE.contains(&self.fstype.as_str()) && !self.mounted && !is_group_member(self)
    }

    /// Looked at, and holds no operating system.
    fn looked_clean(&self) -> bool {
        matches!(self.look, Some(Look::Empty | Look::Files))
    }

    /// Takes the file system type, label and number from `blkid -p -o export`
    /// output when lsblk had none. Never overwrites what lsblk found.
    pub fn fill_from_blkid(&mut self, export: &str) {
        let kv = parse_blkid_export(export);
        let get = |k: &str| kv.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        if self.fstype.is_empty() {
            self.fstype = get("TYPE").unwrap_or_default();
            if self.fs_label.is_empty() {
                self.fs_label = get("LABEL").unwrap_or_default();
            }
            if self.fs_uuid.is_empty() {
                self.fs_uuid = get("UUID").unwrap_or_default().to_ascii_lowercase();
            }
        }
    }
}

// --------------------------------------------------------------- parse

/// A text field; numbers are accepted too (old lsblk printed strings).
fn text(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// A size in bytes: a number (lsblk >= 2.33 with `--bytes`) or a string.
fn bytes(v: &Value, key: &str) -> u64 {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

/// A flag: JSON boolean, or `"1"`/`"0"`/`"true"`/`"false"` in old output.
fn flag(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_u64() == Some(1),
        Some(Value::String(s)) => matches!(s.trim(), "1" | "true"),
        _ => false,
    }
}

/// Mounted: any non-null entry in `mountpoints` (or old `mountpoint`).
fn mounted_here(v: &Value) -> bool {
    let set = |m: &Value| matches!(m, Value::String(s) if !s.is_empty());
    match v.get("mountpoints") {
        Some(Value::Array(a)) => a.iter().any(set),
        _ => v.get("mountpoint").is_some_and(set),
    }
}

fn children(v: &Value) -> &[Value] {
    v.get("children")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// This node or anything below it is mounted.
fn mounted_tree(v: &Value) -> bool {
    mounted_here(v) || children(v).iter().any(mounted_tree)
}

/// Kernel names that are not connected disks, even when lsblk calls them
/// `disk` (zram does), and eMMC hardware boot areas.
pub(super) fn not_a_disk(name: &str) -> bool {
    ["loop", "zram", "ram", "nbd", "md", "dm-", "sr", "fd"]
        .iter()
        .any(|p| name.starts_with(p))
        || (name.starts_with("mmcblk") && (name.contains("boot") || name.ends_with("rpmb")))
}

/// lsblk calls eMMC and memory cards both `mmc`: a card is what the kernel
/// calls one (`sd_cards`), anything else is the computer's own memory.
fn transport(tran: &str, name: &str, sd_cards: &[String]) -> Transport {
    if tran == "mmc" || name.starts_with("mmcblk") {
        return if sd_cards.iter().any(|c| c == name) {
            Transport::Mmc
        } else {
            Transport::Emmc
        };
    }
    match tran {
        "sata" | "ata" => Transport::Sata,
        "nvme" => Transport::Nvme,
        "usb" => Transport::Usb,
        "virtio" => Transport::Virtio,
        _ if name.starts_with("nvme") => Transport::Nvme,
        _ if name.starts_with("vd") => Transport::Virtio,
        _ => Transport::Other,
    }
}

fn part_type(raw: &str) -> PartType {
    if let Some(hex) = raw.strip_prefix("0x") {
        return u8::from_str_radix(hex, 16).map_or(PartType::Unknown, PartType::Mbr);
    }
    if raw.len() == 36
        && raw.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
    {
        return PartType::Gpt(raw.to_ascii_uppercase());
    }
    PartType::Unknown
}

fn partition(v: &Value) -> Partition {
    Partition {
        name: text(v, "name"),
        size_bytes: bytes(v, "size"),
        part_type: part_type(&text(v, "parttype")),
        label: text(v, "partlabel"),
        partuuid: text(v, "partuuid").to_ascii_lowercase(),
        fstype: text(v, "fstype"),
        fs_label: text(v, "label"),
        fs_uuid: text(v, "uuid").to_ascii_lowercase(),
        boot_flag: text(v, "partflags").eq_ignore_ascii_case(MBR_BOOT_FLAG),
        mounted: mounted_tree(v),
        look: None,
        archive_disks: None,
    }
}

/// Empty for a disk that gives no serial number worth reading out.
fn serial_end(serial: &str) -> String {
    let all: Vec<char> = serial.chars().filter(char::is_ascii_alphanumeric).collect();
    if all.len() < 4 || all.iter().all(|c| *c == '0') {
        return String::new();
    }
    all[all.len() - 4..].iter().collect()
}

fn disk(v: &Value, sd_cards: &[String]) -> Disk {
    let name = text(v, "name");
    let transport = transport(&text(v, "tran").to_ascii_lowercase(), &name, sd_cards);
    let model = text(v, "model")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let model = match (model.is_empty(), transport) {
        (false, _) => model,
        (true, Transport::Mmc) => "Memory card".into(),
        (true, Transport::Emmc) => "Built-in memory".into(),
        (true, _) => "Unknown disk".into(),
    };
    Disk {
        model,
        size_bytes: bytes(v, "size"),
        transport,
        // A SATA or NVMe disk on a hot-plug port is still inside the
        // computer (review of 967a375): only the removable flag makes it
        // outside, so Live never treats it as an outside disk.
        removable: flag(v, "rm")
            || (flag(v, "hotplug") && !matches!(transport, Transport::Sata | Transport::Nvme)),
        medium_out: flag(v, "rm"),
        plugged: v["disk-seq"]
            .as_u64()
            .map_or_else(String::new, |n| n.to_string()),
        serial_end: serial_end(&text(v, "serial")),
        rotational: flag(v, "rota"),
        read_only: flag(v, "ro"),
        table: text(v, "pttype"),
        fstype: text(v, "fstype"),
        fs_label: text(v, "label"),
        partitions: children(v)
            .iter()
            .filter(|c| text(c, "type") == "part")
            .map(partition)
            .collect(),
        mounted: mounted_tree(v),
        own_archive: false,
        name,
    }
}

/// Every connected disk in `lsblk --json --bytes --tree` output, in lsblk's
/// order. `sd_cards`: see [`Context::sd_cards`]. Refuses (`ALP-INST-400`)
/// output that is not lsblk's JSON.
pub fn parse_lsblk(json: &str, sd_cards: &[String]) -> Result<Vec<Disk>> {
    let fail = |detail: String| HwError {
        code: CODE_DISK_LIST,
        detail,
    };
    let v: Value = serde_json::from_str(json).map_err(|e| fail(format!("lsblk JSON: {e}")))?;
    let list = v
        .get("blockdevices")
        .and_then(Value::as_array)
        .ok_or_else(|| fail("lsblk JSON has no blockdevices array".into()))?;
    Ok(list
        .iter()
        .filter(|d| text(d, "type") == "disk" && !not_a_disk(&text(d, "name")))
        // Without a name it cannot be used, only confuse.
        .filter(|d| !text(d, "name").is_empty())
        .map(|d| disk(d, sd_cards))
        .collect())
}

// ------------------------------------------------------------- systems

/// An operating system found on a disk. Ordered from most to least
/// specific; the most specific finding is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum System {
    AlpOs,
    Windows,
    MacOs,
    Linux,
    ChromeOs,
    /// BSD, Solaris, Haiku, QNX.
    Other,
    /// A start stick or disc image of some system (`iso9660`, `udf`).
    StartMedia,
    /// A boot partition (EFI, or an MBR boot flag) of a system not named.
    Unknown,
}

fn gpt(p: &Partition) -> Option<&str> {
    match &p.part_type {
        PartType::Gpt(g) => Some(g.as_str()),
        _ => None,
    }
}

fn mbr(p: &Partition) -> Option<u8> {
    match p.part_type {
        PartType::Mbr(b) => Some(b),
        _ => None,
    }
}

fn in_list(g: Option<&str>, list: &[&str]) -> bool {
    g.is_some_and(|g| list.contains(&g))
}

fn system_by_fstype(fstype: &str) -> Option<System> {
    match fstype {
        "BitLocker" | "ReFS" => Some(System::Windows),
        "apfs" | "hfsplus" | "hfs" | "cs_fvault2" => Some(System::MacOs),
        "swap" | "swsuspend" | "DM_verity_hash" | "erofs" | "squashfs" => Some(System::Linux),
        "iso9660" | "udf" => Some(System::StartMedia),
        _ => None,
    }
}

/// The systems one partition shows, given facts about its disk.
/// `windows_disk`: the disk looks like Windows' own (see [`find_system`]).
/// `leftovers`: only boot leftovers and files are on the disk
/// ([`no_system_inside`]).
fn partition_systems(p: &Partition, windows_disk: bool, leftovers: bool, out: &mut Vec<System>) {
    let g = gpt(p);
    let m = mbr(p);
    if p.label == "alp-state" || (in_list(g, LINUX_SYSTEM) && p.label.starts_with("alp-os_")) {
        out.push(System::AlpOs);
    }
    if (in_list(g, &[WIN_RECOVERY]) && !leftovers)
        || m == Some(0x27)
        || (windows_disk && g == Some(MS_RESERVED))
    {
        out.push(System::Windows);
    }
    match p.look {
        Some(Look::Windows) => out.push(System::Windows),
        Some(Look::Linux) => out.push(System::Linux),
        _ => {}
    }
    if p.fstype == "ntfs" && (windows_disk || p.boot_flag) {
        out.push(System::Windows);
    }
    if in_list(g, APPLE_SYSTEM) || matches!(m, Some(0xab | 0xaf)) {
        out.push(System::MacOs);
    }
    if in_list(g, LINUX_SYSTEM) || g == Some(BIOS_BOOT) || m == Some(0x82) {
        out.push(System::Linux);
    }
    if m == Some(0x83) && p.boot_flag {
        out.push(System::Linux);
    }
    if in_list(g, CHROMEOS_SYSTEM) {
        out.push(System::ChromeOs);
    }
    if in_list(g, OTHER_SYSTEM) || matches!(m, Some(0xa5 | 0xa6 | 0xa9 | 0xbf)) {
        out.push(System::Other);
    }
    if let Some(s) = system_by_fstype(&p.fstype) {
        out.push(s);
    }
    // EFI system partition, a vendor tool partition, any active MBR
    // partition, or a FAT partition named like a boot partition.
    let boot_name = matches!(
        p.fs_label.to_ascii_lowercase().as_str(),
        "boot" | "bootfs" | "system-boot" | "efi"
    );
    if (g == Some(ESP) && !leftovers)
        || matches!(m, Some(0xef | 0xde | 0x12))
        || p.boot_flag
        || (p.fstype == "vfat" && boot_name && !(g == Some(ESP) && leftovers))
    {
        out.push(System::Unknown);
    }
}

/// An install of ALP-OS that stopped before its last step: the ESP still
/// carries [`UNFINISHED_LABEL`], every partition is one the installer makes,
/// and its index and photo partitions are still blank. The next try may
/// erase it (strong confirmation), instead of the disk being greyed out for
/// good. The mark alone proves nothing: a power cut right before the last
/// step leaves it on a system that works, and its first start then puts an
/// index and photos there, encrypted or not. A partition udev could not
/// read has no label either, so it is not "ours" and the disk stays greyed.
pub fn unfinished_install(d: &Disk) -> bool {
    let ours = |p: &Partition| {
        let l = p.label.as_str();
        (l == UNFINISHED_LABEL && gpt(p) == Some(ESP))
            || (l.starts_with("alp-os_") && in_list(gpt(p), LINUX_SYSTEM))
            || (l == "_empty" && in_list(gpt(p), LINUX_SYSTEM))
            || l == "alp-state"
            || (matches!(l, "alp-index" | "alp-data") && p.fstype.is_empty())
            || (l == "ALP-REPORT" && gpt(p) == Some(LINUX_GENERIC))
    };
    d.table == "gpt"
        && d.fstype.is_empty()
        && d.partitions.iter().any(|p| p.label == UNFINISHED_LABEL)
        && d.partitions
            .iter()
            .all(|p| ours(p) && p.fstype != "crypto_LUKS" && !is_group_member(p) && !p.mounted)
}

/// A disk of an ALP-OS archive that a new install may open again with the
/// recovery words (docs/plans/0.2.8-reopen-archive.md): every partition is
/// an `alp-data` partition holding the pool's LUKS container (label
/// `alp-pool`). It stays "not usable" (never erased); the plan may only name
/// it to reopen. An unencrypted pool (Btrfs labelled `alp-pool` directly
/// on the partition, owner decision 2026-11-29) is opened again too, without
/// words.
/// A photos disk prepared at the first start (or by keep-running) whose
/// archive was never made: a GPT disk holding only `alp-data` partitions
/// with nothing on them (ADR 0032; a power cut after partitioning and
/// before the seed was written). It may be chosen again, with the strong
/// warning; any file system or encryption on it keeps it greyed.
pub fn unfinished_archive(d: &Disk) -> bool {
    d.table == "gpt"
        && d.fstype.is_empty()
        && !d.mounted
        && !d.partitions.is_empty()
        && d.partitions.iter().all(|p| {
            p.label == "alp-data" && p.fstype.is_empty() && !p.mounted && !is_group_member(p)
        })
}

pub fn reopenable(d: &Disk) -> bool {
    let kind = |fstype: &str| {
        d.partitions.iter().all(|p| {
            p.label == "alp-data" && p.fstype == fstype && p.fs_label == "alp-pool" && !p.mounted
        })
    };
    d.table == "gpt"
        && !d.mounted
        && !d.partitions.is_empty()
        && (kind("crypto_LUKS") || kind("btrfs"))
}

/// An old archive ([`reopenable`]) whose members are encrypted (the pool's
/// LUKS containers): it opens only with its keys. An unencrypted one
/// (Btrfs directly on the partitions) is `false`, and so is any disk that
/// is not an old archive.
pub fn reopenable_encrypted(d: &Disk) -> bool {
    reopenable(d) && d.partitions.iter().all(|p| p.fstype == "crypto_LUKS")
}

/// The columns of `lsblk` that [`parse_lsblk`] reads.
pub const LIST_COLUMNS: &str = "NAME,PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,RM,HOTPLUG,DISK-SEQ,ROTA,RO,PTTYPE,PARTTYPE,PARTUUID,PARTLABEL,PARTFLAGS,FSTYPE,LABEL,UUID,MOUNTPOINTS";

/// The file system label of every part of an ALP-Archive.
pub const POOL_LABEL: &str = "alp-pool";

/// The partitions of `d` that hold, or may hold, a part of an ALP-Archive.
pub(super) fn archive_parts(d: &Disk) -> impl Iterator<Item = &Partition> {
    d.partitions
        .iter()
        .filter(|p| p.fs_label == POOL_LABEL || (p.label == "alp-data" && !p.fstype.is_empty()))
}

/// Could an archive's part on `a` and one on `b` be halves of the same
/// ALP-Archive? Erasing one of them would then take what the other needs.
/// No only when both are unencrypted and say they are different archives:
/// an encrypted one does not tell before it is opened.
pub fn maybe_one_archive(a: &Disk, b: &Disk) -> bool {
    let parts = |d: &'_ Disk| {
        archive_parts(d)
            .map(|p| (p.fstype == "btrfs" && !p.fs_uuid.is_empty()).then(|| p.fs_uuid.clone()))
            .collect::<Vec<_>>()
    };
    let (a, b) = (parts(a), parts(b));
    a.iter().any(|x| {
        b.iter().any(|y| match (x, y) {
            (Some(x), Some(y)) => x == y,
            _ => true,
        })
    })
}

/// The most specific operating system on the disk, if any (plan (b)).
pub fn find_system(d: &Disk) -> Option<System> {
    systems(d).into_iter().min()
}

/// Every operating system the disk shows.
fn systems(d: &Disk) -> Vec<System> {
    let leftovers = no_system_inside(d);
    let windows_disk = !leftovers
        && !windows_data_disk(d)
        && d.partitions
            .iter()
            .any(|p| in_list(gpt(p), &[ESP, MS_RESERVED, WIN_RECOVERY]));
    let mut found = Vec::new();
    if let Some(s) = system_by_fstype(&d.fstype) {
        found.push(s);
    }
    for p in &d.partitions {
        partition_systems(p, windows_disk, leftovers, &mut found);
    }
    found
}

/// A disk Windows formatted for files only (field report 0.3.1): GPT
/// with its "Microsoft reserved" partition (Windows makes one on every
/// disk it formats) and no EFI system or recovery partition, every other
/// partition looked at read-only and holding no operating system. Any
/// partition that could not be looked at keeps it a Windows disk.
pub fn windows_data_disk(d: &Disk) -> bool {
    d.table == "gpt"
        && d.partitions.iter().any(|p| gpt(p) == Some(MS_RESERVED))
        && d.partitions.iter().all(|p| {
            let g = gpt(p);
            (g == Some(MS_RESERVED) && p.fstype.is_empty()) || (p.looked_clean() && g != Some(ESP))
        })
        && !d
            .partitions
            .iter()
            .any(|p| in_list(gpt(p), &[ESP, WIN_RECOVERY]))
}

/// A disk plugged in from outside that was looked at whole and holds no
/// operating system (field report 0.3.3): GPT, and every partition was
/// looked at read-only without finding one, or is Windows' reserved
/// partition (which has no file system), or is exFAT that could not be
/// looked at (no system starts from exFAT; it counts as files). An EFI system or recovery
/// partition left from an erased Windows, or made by a Mac on every disk
/// it formats, is then no system by itself; the files in it still count
/// as files. A disk inside the computer keeps the stricter rule: its EFI
/// system partition may start the Windows on another disk.
pub fn no_system_inside(d: &Disk) -> bool {
    d.table == "gpt"
        && !d.is_internal()
        && !d.partitions.is_empty()
        && d.partitions.iter().all(|p| {
            gpt(p) == Some(MS_RESERVED)
                || p.looked_clean()
                || (p.fstype == "exfat" && p.look.is_none())
        })
}

fn is_group_member(p: &Partition) -> bool {
    in_list(gpt(p), GROUP_TYPES)
        || matches!(mbr(p), Some(0x8e | 0xfd))
        || is_group_fstype(&p.fstype)
}

fn is_group_fstype(f: &str) -> bool {
    f.ends_with("_raid_member")
        || matches!(
            f,
            "LVM2_member"
                | "LVM1_member"
                | "zfs_member"
                | "bcache"
                | "ceph_bluestore"
                | "drbd"
                | "VMFS_volume_member"
                | "stratis"
                | "vdo"
        )
}

// ------------------------------------------------------------ verdicts

/// Sizes from the hardware profile (`min_single_disk_bytes`,
/// `min_system_disk_bytes`) and the data disk minimum (open question in the
/// plan: the profile has none yet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub system_and_data_bytes: u64,
    pub system_bytes: u64,
    /// An archive disk must be bigger than this (owner 2026-11-29: "above
    /// 2 GB").
    pub data_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context<'a> {
    /// Kernel name of the disk ALP-OS runs from (from `alp_hw::inspect`),
    /// or `None` when it was not found.
    pub boot_disk: Option<&'a str>,
    /// Kernel names of the memory cards (from `alp_hw::inspect::sd_cards`);
    /// lsblk cannot tell them from built-in eMMC.
    pub sd_cards: &'a [String],
    pub limits: Limits,
    /// 0.3: the computer's own disks with Windows or macOS, and the disks
    /// with an old ALP-OS (owner 2026-12-30), that the person confirmed, one
    /// by one, in the delete wizard (popup, STOP, LAST CHANCE;
    /// `alp-installer --delete-os`). Only those become usable, after the
    /// same warnings as any other system; every other such disk stays
    /// refused. The disk ALP-OS runs from is refused whatever is in here.
    pub delete_os: &'a [String],
    /// The disks with an old ALP-Archive that the person confirmed
    /// destroying in the same wizard (`alp-installer --destroy-archive`).
    /// Only a disk that is nothing but an old archive ([`reopenable`])
    /// becomes usable; every other archive disk stays refused.
    pub destroy_archive: &'a [String],
    /// What this system itself uses now, which the disk list cannot tell.
    pub ours: Ours<'a>,
}

/// The disks this running system holds, and its own archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ours<'a> {
    /// `/sys` of the running system ([`super::in_use::busy`]); `None`: only
    /// the disk list is asked (tests).
    pub sys: Option<&'a std::path::Path>,
    /// Partition UUIDs of the archive this system has on record: its disks
    /// are never destroyed as "an old archive", not even while it is closed.
    pub archive_parts: &'a [String],
}

/// What a usable disk can be used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The only disk: system and archive on it.
    SystemAndData,
    /// The system disk next to separate data disks.
    System,
    /// A data disk of the archive.
    Data,
}

/// What is on a usable disk now, so the confirm screen can say exactly
/// what will be erased.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Contents {
    Empty,
    /// One plain line per partition or whole-disk file system, e.g.
    /// `ntfs "Photos" (4000 GB)`.
    Files(Vec<String>),
}

impl Contents {
    /// Using this disk erases something on it: the confirm screen shows
    /// the strong warning naming it and asks for the slide (owner decision
    /// 2026-11-24). Disks with an operating system never get this far.
    pub fn will_erase_files(&self) -> bool {
        matches!(self, Contents::Files(_))
    }
}

/// What first setup may do with a disk that holds an operating system
/// (owner, 2026-12-12, tests on real computers). Not wired into the
/// verdicts yet: today every system makes a disk unusable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsPolicy {
    /// No operating system found: the disk may be used.
    Free,
    /// An operating system was found: formatting is offered only after the
    /// warning screens, the ALP-OS Password and the slide.
    AfterWarnings,
    /// Windows or macOS on the computer's own internal disk: first setup
    /// does not format it; only Settings > Advanced > disk options may,
    /// later.
    BlockedInSetup,
}

/// The policy for one disk. `found` is what [`partition_systems`] saw
/// (most specific first or any order), `internal` is true for a disk built
/// into the computer (not USB or removable), `from_settings` is true when
/// the request comes from Settings > Advanced instead of first setup.
pub fn os_policy(found: &[System], internal: bool, from_settings: bool) -> OsPolicy {
    // ALP-OS itself and start media are not decided here: see `verdict`.
    if found.is_empty() {
        return OsPolicy::Free;
    }
    let desktop = found
        .iter()
        .any(|s| matches!(s, System::Windows | System::MacOs));
    if desktop && internal && !from_settings {
        OsPolicy::BlockedInSetup
    } else {
        OsPolicy::AfterWarnings
    }
}

/// Why a disk cannot be used. One per disk: the first that applies, in
/// this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    BootStick,
    InUse,
    NoMedium,
    ReadOnly,
    HoldsSystem(System),
    DiskGroup,
    AlpArchive,
    Encrypted,
    TooSmall {
        size_bytes: u64,
        needed_bytes: u64,
    },
    /// A USB or removable disk while the start stick was not found.
    StartStickUnknown,
}

impl Reason {
    /// Stable key for the translation files (spec 2.2).
    pub fn key(&self) -> &'static str {
        match self {
            Reason::BootStick => "boot_stick",
            Reason::InUse => "in_use",
            Reason::NoMedium => "no_medium",
            Reason::ReadOnly => "read_only",
            Reason::HoldsSystem(s) => match s {
                System::AlpOs => "holds_alp_os",
                System::Windows => "holds_windows",
                System::MacOs => "holds_macos",
                System::Linux => "holds_linux",
                System::ChromeOs => "holds_chromeos",
                System::Other => "holds_other_system",
                System::StartMedia => "holds_start_media",
                System::Unknown => "holds_unknown_system",
            },
            Reason::DiskGroup => "disk_group",
            Reason::AlpArchive => "alp_archive",
            Reason::Encrypted => "encrypted",
            Reason::TooSmall { .. } => "too_small",
            Reason::StartStickUnknown => "start_stick_unknown",
        }
    }

    /// English fallback text (the screen uses the translation of `key`).
    pub fn text(&self) -> String {
        let system = |what: &str| {
            format!("Holds {what}. ALP-OS does not erase a disk with an operating system.")
        };
        match self {
            Reason::BootStick => "This is the USB stick ALP-OS started from.".into(),
            Reason::InUse => "In use right now.".into(),
            Reason::NoMedium => "No card or disk inserted.".into(),
            Reason::ReadOnly => "Write-protected (check the lock switch on the card).".into(),
            Reason::HoldsSystem(s) => system(match s {
                System::AlpOs => "an ALP-OS system",
                System::Windows => "Windows",
                System::MacOs => "macOS",
                System::Linux => "Linux",
                System::ChromeOs => "ChromeOS",
                System::Other => "another operating system",
                System::StartMedia => "a start-up stick or disc of another system",
                System::Unknown => "a start-up area of another system",
            }),
            Reason::DiskGroup => "Part of a disk group another system uses.".into(),
            Reason::AlpArchive => "Already holds an ALP-OS archive.".into(),
            Reason::Encrypted => "Holds encrypted data ALP-OS cannot look inside.".into(),
            Reason::TooSmall {
                size_bytes,
                needed_bytes,
            } => format!(
                "Too small: {}, at least {} needed.",
                size_text(*size_bytes),
                size_text(*needed_bytes)
            ),
            Reason::StartStickUnknown => {
                "ALP-OS could not tell which USB stick it started from, so it uses no USB disk."
                    .into()
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Usable {
        roles: Vec<Role>,
        contents: Contents,
    },
    NotUsable(Reason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assessed {
    pub disk: Disk,
    pub verdict: Verdict,
}

/// Decimal size, as disk makers count: GB below 1 TB, TB above.
pub fn size_text(bytes: u64) -> String {
    if bytes >= 1_000_000_000_000 {
        let t = bytes as f64 / 1e12;
        if (t - t.round()).abs() < 0.05 {
            format!("{t:.0} TB")
        } else {
            format!("{t:.1} TB")
        }
    } else {
        super::gb(bytes)
    }
}

fn contents(d: &Disk) -> Contents {
    let describe = |fstype: &str, label: &str, size: u64| {
        let what = if fstype.is_empty() || fstype == UNREAD {
            "unknown contents"
        } else {
            fstype
        };
        if label.is_empty() {
            format!("{what} ({})", size_text(size))
        } else {
            format!("{what} \"{label}\" ({})", size_text(size))
        }
    };
    // Left out: partitions looked at and found empty, and Windows'
    // reserved partition of a disk it formatted for files only.
    let data_only = windows_data_disk(d) || no_system_inside(d);
    let mut v: Vec<String> = d
        .partitions
        .iter()
        .filter(|p| p.look != Some(Look::Empty))
        .filter(|p| !(data_only && gpt(p) == Some(MS_RESERVED)))
        .map(|p| describe(&p.fstype, &p.fs_label, p.size_bytes))
        .collect();
    if v.is_empty() && !d.partitions.is_empty() {
        return Contents::Empty;
    }
    if v.is_empty() && !d.fstype.is_empty() {
        v.push(describe(&d.fstype, &d.fs_label, d.size_bytes));
    }
    // 0.3: empty means no signature at all. A partition table with no
    // partitions the kernel loaded may still hold some (not re-read yet,
    // or a kind the kernel lacks).
    if v.is_empty() && !d.table.is_empty() {
        v.push(format!(
            "a partition table ({}) the system could not read ({})",
            d.table,
            size_text(d.size_bytes)
        ));
    }
    if v.is_empty() {
        Contents::Empty
    } else {
        Contents::Files(v)
    }
}

fn verdict(d: &Disk, ctx: &Context, stick_found: bool) -> Verdict {
    let no = Verdict::NotUsable;
    if stick_found && ctx.boot_disk == Some(d.name.as_str()) {
        return no(Reason::BootStick);
    }
    if d.mounted {
        return no(Reason::InUse);
    }
    if d.size_bytes == 0 {
        return no(Reason::NoMedium);
    }
    if d.read_only {
        return no(Reason::ReadOnly);
    }
    let unfinished = unfinished_install(d) || unfinished_archive(d);
    let destroy = ctx.destroy_archive.contains(&d.name) && reopenable(d) && !d.own_archive;
    // Owner 2026-12-12 (tests on real computers): a disk with some other
    // operating system may be erased after the warning screens; Windows or
    // macOS on the computer's own disk only once it was confirmed by name,
    // and start media never.
    let mut os_line: Option<String> = None;
    // An ALP-OS that does not run now, confirmed by name (owner 2026-12-30).
    let mut old_alp_os = false;
    if !unfinished && let Some(s) = find_system(d) {
        // All of them count, not only the one that is named: a start stick
        // with a Linux partition of its own stays a start stick. Inside the
        // computer it is an old mark that a later system left on its disk.
        let found = systems(d);
        let confirmed = ctx.delete_os.contains(&d.name);
        if found.contains(&System::StartMedia) && s != System::AlpOs && !d.is_internal() {
            return no(Reason::HoldsSystem(System::StartMedia));
        }
        // Only while the running system's own disk is known, or this could
        // be it. Nor one with Windows or macOS as well, or a start stick:
        // the warning names only the old ALP-OS.
        let desktop = |s: &System| matches!(s, System::Windows | System::MacOs);
        old_alp_os = s == System::AlpOs
            && confirmed
            && stick_found
            && !d.own_archive
            && !found.iter().any(desktop)
            && (d.is_internal() || !found.contains(&System::StartMedia));
        let erasable = match s {
            System::AlpOs => old_alp_os,
            System::StartMedia => false,
            _ => os_policy(&found, d.is_internal(), confirmed) == OsPolicy::AfterWarnings,
        };
        if !erasable {
            return no(Reason::HoldsSystem(s));
        }
        os_line = Some(format!(
            "an operating system ({})",
            Reason::HoldsSystem(s)
                .text()
                .trim_start_matches("Holds ")
                .split('.')
                .next()
                .unwrap_or("")
        ));
        if old_alp_os {
            let archive = d.partitions.iter().any(|p| p.label == "alp-data");
            os_line = Some(if archive {
                "an old ALP-OS system and its ALP-Archive, with all photos and files".into()
            } else {
                "an old ALP-OS system".into()
            });
        }
    }
    if is_group_fstype(&d.fstype) || d.partitions.iter().any(is_group_member) {
        return no(Reason::DiskGroup);
    }
    if !unfinished && !destroy && !old_alp_os && d.partitions.iter().any(|p| p.label == "alp-data")
    {
        return no(Reason::AlpArchive);
    }
    // Encrypted by another system: like a disk with files, after the warning
    // screens (owner, 2026-12-26). Never one that calls itself our archive's
    // but does not look like one: there may be photos in it. Nor one with
    // Windows or macOS as well: that system's warning would not say that
    // there is more.
    if !destroy && !old_alp_os && encrypted(d) {
        let ours = |l: &str| l == "alp-pool";
        if ours(&d.fs_label)
            || d.partitions.iter().any(|p| ours(&p.fs_label))
            || matches!(find_system(d), Some(System::Windows | System::MacOs))
        {
            return no(Reason::Encrypted);
        }
        let line = "encrypted data ALP-OS cannot look inside".to_string();
        os_line = Some(os_line.map_or(line.clone(), |os| format!("{os}, {line}")));
    }
    let lim = ctx.limits;
    let internal = d.is_internal();
    let mut roles = Vec::new();
    if internal && d.size_bytes >= lim.system_and_data_bytes {
        roles.push(Role::SystemAndData);
    }
    if internal && d.size_bytes >= lim.system_bytes {
        roles.push(Role::System);
    }
    // Owner 2026-11-29: an archive disk must be *above* the minimum.
    if d.size_bytes > lim.data_bytes {
        roles.push(Role::Data);
    }
    if roles.is_empty() {
        let needed = if internal {
            lim.system_bytes.min(lim.data_bytes)
        } else {
            lim.data_bytes
        };
        return no(Reason::TooSmall {
            size_bytes: d.size_bytes,
            needed_bytes: needed,
        });
    }
    if !stick_found && !internal {
        return no(Reason::StartStickUnknown);
    }
    Verdict::Usable {
        roles,
        contents: if destroy {
            Contents::Files(vec!["an old ALP-Archive".into()])
        } else if unfinished_archive(d) {
            Contents::Files(vec!["an unfinished ALP-OS photos disk".into()])
        } else if unfinished {
            Contents::Files(vec!["an unfinished ALP-OS install".into()])
        } else {
            match (os_line, contents(d)) {
                (Some(line), Contents::Files(mut v)) => {
                    v.insert(0, line);
                    Contents::Files(v)
                }
                (Some(line), Contents::Empty) => Contents::Files(vec![line]),
                (None, c) => c,
            }
        },
    }
}

/// 0.3: would this disk, refused now for Windows or macOS on the
/// computer's own disk or for an old ALP-OS, be usable once the person
/// confirms deleting that system in the wizard? False when another reason
/// (too small, disk group, encrypted data beside it, ...) would still refuse
/// it, so the screen never offers a delete the installer would then reject.
pub fn usable_if_os_deleted(d: &Disk, ctx: &Context) -> bool {
    roles_if_os_deleted(d, ctx).is_some()
}

/// What [`usable_if_os_deleted`] could then be used for.
pub fn roles_if_os_deleted(d: &Disk, ctx: &Context) -> Option<Vec<Role>> {
    let ctx = Context {
        delete_os: std::slice::from_ref(&d.name),
        ..*ctx
    };
    match verdict(d, &ctx, ctx.boot_disk.is_some()) {
        Verdict::Usable { roles, .. } => Some(roles),
        Verdict::NotUsable(_) => None,
    }
}

const LUKS: &str = "crypto_LUKS";

/// Something on the disk is encrypted (LUKS, as Linux does it).
pub fn encrypted(d: &Disk) -> bool {
    d.fstype == LUKS || d.partitions.iter().any(|p| p.fstype == LUKS)
}

/// Would this old archive disk be usable once the person confirms
/// destroying the archive in the wizard, and for what? (As
/// [`roles_if_os_deleted`]; no role: still refused.)
pub fn roles_if_archive_destroyed(d: &Disk, ctx: &Context) -> Vec<Role> {
    let c = Context {
        destroy_archive: std::slice::from_ref(&d.name),
        ..*ctx
    };
    match verdict(d, &c, ctx.boot_disk.is_some()) {
        Verdict::Usable { roles, .. } => roles,
        Verdict::NotUsable(_) => Vec::new(),
    }
}

/// A verdict for every disk (plan (a)), in the order given.
pub fn assess(disks: Vec<Disk>, ctx: &Context) -> Vec<Assessed> {
    let stick_found = ctx
        .boot_disk
        .is_some_and(|b| disks.iter().any(|d| d.name == b));
    disks
        .into_iter()
        .map(|disk| Assessed {
            verdict: verdict(&disk, ctx, stick_found),
            disk,
        })
        .collect()
}

/// Parse lsblk's JSON and assess every disk.
pub fn discover(lsblk_json: &str, ctx: &Context) -> Result<Vec<Assessed>> {
    Ok(assess(parse_lsblk(lsblk_json, ctx.sd_cards)?, ctx))
}

/// The program and arguments that list every signature on a whole disk
/// that looks empty to lsblk: `wipefs --no-act --json /dev/<name>`. It
/// reads the disk itself (lsblk only reads the udev cache, which can miss
/// a signature), writes nothing, exits 0 with a (maybe empty) list, and
/// exits 1 when it cannot open or probe the disk. (blkid was not used: it
/// exits 2 both for "nothing found" and for a disk it cannot open; review
/// 2026-12-21, checked with util-linux 2.39.3.)
pub const SIGNATURE_PROBE: &str = "wipefs";

pub fn signature_probe_args(name: &str) -> Vec<String> {
    vec!["--no-act".into(), "--json".into(), format!("/dev/{name}")]
}

/// Like [`discover`], but a disk that looks empty to lsblk (no partition
/// and no file system on the whole disk) is read again with `probe`: the
/// JSON of [`SIGNATURE_PROBE`] when it exited 0, `None` when it failed.
/// 0.3 rule: "empty" means no signature at all, because an empty disk is
/// used without the delete warnings. A failed or unreadable probe never
/// counts as empty.
pub fn discover_probed(
    lsblk_json: &str,
    ctx: &Context,
    probe: &mut dyn FnMut(&str) -> Option<String>,
) -> Result<Vec<Assessed>> {
    discover_looked(lsblk_json, ctx, probe, &mut |_| None)
}

/// [`discover_probed`], and every partition that [`Partition::may_look`]
/// is looked at read-only by `look` (`None`: could not look). Only disks
/// that are not in use, and never the start stick.
pub fn discover_looked(
    lsblk_json: &str,
    ctx: &Context,
    probe: &mut dyn FnMut(&str) -> Option<String>,
    look: &mut dyn FnMut(&Partition) -> Option<Look>,
) -> Result<Vec<Assessed>> {
    let mut disks = parse_lsblk(lsblk_json, ctx.sd_cards)?;
    for d in &mut disks {
        d.own_archive = d
            .partitions
            .iter()
            .any(|p| ctx.ours.archive_parts.iter().any(|u| p.is_uuid(u)));
        // A RAID or LVM disk keeps its own reason (part of a group).
        let group = is_group_fstype(&d.fstype) || d.partitions.iter().any(is_group_member);
        d.mounted |= !group
            && ctx
                .ours
                .sys
                .is_some_and(|sys| super::in_use::busy(sys, &d.name));
    }
    // One refused whatever is on it is not asked: a slow reader without a
    // card would hold up the whole list.
    let refused = |d: &Disk| {
        d.mounted || d.read_only || d.size_bytes == 0 || ctx.boot_disk == Some(d.name.as_str())
    };
    for d in disks.iter_mut().filter(|d| d.looks_empty() && !refused(d)) {
        if !probe(&d.name).is_some_and(|j| d.fill_from_wipefs(&j)) {
            d.fstype = UNREAD.into();
        }
    }
    // An archive's part is only empty when it really carries nothing: lsblk's
    // empty answer may be a read error or an entry udev did not fill yet,
    // never proof. An "unfinished" disk is free to take again (K018-04), and
    // one that holds half an archive must not be erased beside the other
    // half ([`maybe_one_archive`]).
    for d in disks
        .iter_mut()
        .filter(|d| unfinished_archive(d) || unfinished_install(d) || !refused(d))
    {
        let empty = |p: &&mut Partition| p.label == "alp-data" && p.fstype.is_empty();
        for p in d.partitions.iter_mut().filter(empty) {
            if !probe(&p.name).is_some_and(|j| p.fill_from_wipefs(&j)) {
                p.fstype = UNREAD.into();
            }
        }
    }
    for d in disks
        .iter_mut()
        .filter(|d| !d.mounted && ctx.boot_disk != Some(d.name.as_str()))
    {
        for p in d.partitions.iter_mut().filter(|p| p.may_look()) {
            p.look = look(p);
        }
    }
    Ok(assess(disks, ctx))
}

/// The whole-disk "file system" of a disk whose signature probe failed:
/// shown as unknown contents, so it is never used without the warnings.
pub const UNREAD: &str = "unread";

#[cfg(test)]
mod tests {
    /// R06-5 and R06-6: what lsblk says about this plug-in and about the
    /// medium, apart from the bus.
    #[test]
    fn a_disk_says_its_plug_in_and_whether_its_medium_comes_out() {
        let one = |rm: bool, seq: Value| {
            let j = serde_json::json!({"blockdevices": [{"name": "sdb", "type": "disk", "size": 1000,
                "model": "Box", "tran": "usb", "rm": rm, "hotplug": true, "disk-seq": seq}]});
            parse_lsblk(&j.to_string(), &[]).unwrap().remove(0)
        };
        let case = one(false, serde_json::json!(17));
        assert!(case.removable && !case.medium_out);
        assert_eq!(case.plugged, "17");
        let stick = one(true, Value::Null);
        assert!(stick.removable && stick.medium_out);
        assert_eq!(stick.plugged, "");
    }

    #[test]
    fn os_policy_rules() {
        use super::{OsPolicy::*, System::*, os_policy};
        assert_eq!(os_policy(&[], true, false), Free);
        assert_eq!(os_policy(&[Linux], true, false), AfterWarnings);
        assert_eq!(os_policy(&[Windows], false, false), AfterWarnings);
        assert_eq!(os_policy(&[Windows], true, false), BlockedInSetup);
        assert_eq!(os_policy(&[Linux, MacOs], true, false), BlockedInSetup);
        assert_eq!(os_policy(&[Windows], true, true), AfterWarnings);
    }

    use super::*;

    #[test]
    fn an_ssd_on_usb_is_known_by_its_answer_its_flag_or_its_name() {
        let ata = |r: &str| format!(r#"{{"device":{{"type":"sat","protocol":"ATA"}}{r}}}"#);
        use UsbDrive::{Either, Ssd, Turning};
        assert_eq!(usb_drive(&ata(r#","rotation_rate":0"#)), Some(Ssd));
        assert_eq!(usb_drive(&ata(r#","rotation_rate":5400"#)), Some(Turning));
        // It said its name, but not whether it turns.
        assert_eq!(usb_drive(&ata(r#","model_name":"WDC WD20""#)), Some(Either));
        // Asked the ATA way, and nobody answered: a USB stick.
        assert_eq!(usb_drive(&ata("")), None);
        let nvme =
            |r: &str| format!(r#"{{"device":{{"type":"sntjmicron","protocol":"NVMe"}}{r}}}"#);
        assert_eq!(usb_drive(&nvme(r#","model_name":"WDS500G""#)), Some(Ssd));
        assert_eq!(usb_drive(&nvme("")), None);
        assert_eq!(usb_drive(&nvme(r#","model_name":" ""#)), None);
        // "0" from SCSI may mean "not reported".
        assert_eq!(
            usb_drive(
                r#"{"device":{"protocol":"SCSI"},"rotation_rate":0,"model_name":"SanDisk Ultra"}"#
            ),
            None
        );
        assert_eq!(usb_drive("not JSON"), None);
        // The kernel calls it turning, the disk knows better.
        assert!(usb_ssd(Some(Ssd), true, "USB3.0 Adapter"));
        assert!(!usb_ssd(Some(Turning), true, "SSD/HDD Dock"));
        // No answer.
        assert!(usb_ssd(None, false, "Portable"));
        assert!(usb_ssd(Some(Either), false, "Portable"));
        assert!(usb_ssd(None, true, "Samsung Portable SSD T7"));
        assert!(!usb_ssd(None, true, "Elements 25A2"));
    }

    const GB: u64 = 1_000_000_000;
    const TB: u64 = 1_000 * GB;

    fn ctx(boot: Option<&str>) -> Context<'_> {
        Context {
            delete_os: &[],
            destroy_archive: &[],
            ours: Ours::default(),
            boot_disk: boot,
            sd_cards: &[],
            limits: Limits {
                system_and_data_bytes: 64 * GB,
                system_bytes: 32 * GB,
                data_bytes: 32 * GB,
            },
        }
    }

    fn fixture(name: &str) -> &'static str {
        match name {
            "blank" => include_str!("../../tests/fixtures/lsblk/blank.json"),
            // util-linux 2.41 (trixie): an unmounted disk has `mountpoints: []`.
            "blank-trixie" => include_str!("../../tests/fixtures/lsblk/blank-trixie.json"),
            "windows" => include_str!("../../tests/fixtures/lsblk/windows.json"),
            "linux" => include_str!("../../tests/fixtures/lsblk/linux.json"),
            "boot-stick" => include_str!("../../tests/fixtures/lsblk/boot-stick.json"),
            "sd-card" => include_str!("../../tests/fixtures/lsblk/sd-card.json"),
            "data-only" => include_str!("../../tests/fixtures/lsblk/data-only.json"),
            "alp" => include_str!("../../tests/fixtures/lsblk/alp.json"),
            "others" => include_str!("../../tests/fixtures/lsblk/others.json"),
            "old-strings" => include_str!("../../tests/fixtures/lsblk/old-strings.json"),
            _ => unreachable!("no fixture {name}"),
        }
    }

    fn run(name: &str, boot: Option<&str>) -> Vec<Assessed> {
        discover(fixture(name), &ctx(boot)).expect("fixture parses")
    }

    fn verdict_of<'a>(list: &'a [Assessed], disk: &str) -> &'a Verdict {
        &list
            .iter()
            .find(|a| a.disk.name == disk)
            .unwrap_or_else(|| panic!("{disk} not listed"))
            .verdict
    }

    fn reason_of(list: &[Assessed], disk: &str) -> Reason {
        match verdict_of(list, disk) {
            Verdict::NotUsable(r) => *r,
            v => panic!("{disk} should not be usable: {v:?}"),
        }
    }

    fn usable(list: &[Assessed], disk: &str) -> (Vec<Role>, Contents) {
        match verdict_of(list, disk) {
            Verdict::Usable { roles, contents } => (roles.clone(), contents.clone()),
            v => panic!("{disk} should be usable: {v:?}"),
        }
    }

    #[test]
    fn trixie_empty_mountpoints_is_unmounted() {
        let l = run("blank-trixie", Some("sdz"));
        let (roles, _) = usable(&l, "sda");
        assert_eq!(roles, vec![Role::SystemAndData, Role::System, Role::Data]);
    }

    #[test]
    fn blank_internal_disk_takes_every_role() {
        let l = run("blank", Some("sdz"));
        assert_eq!(l.len(), 1);
        let d = &l[0].disk;
        assert_eq!(d.model, "Samsung SSD 870 EVO 500GB");
        assert_eq!(d.transport, Transport::Sata);
        assert_eq!(d.size_bytes, 500_107_862_016);
        // The start stick "sdz" is not in this list: internal disks stay usable.
        let (roles, contents) = usable(&l, "sda");
        assert_eq!(roles, vec![Role::SystemAndData, Role::System, Role::Data]);
        assert_eq!(contents, Contents::Empty);
    }

    /// 0.3: "empty" means no signature at all. A disk lsblk sees as blank
    /// is read again; anything found there, or a failed read, is not empty.
    #[test]
    fn empty_only_when_the_disk_itself_shows_no_signature() {
        let probed = |answer: Option<&str>| {
            let mut asked = Vec::new();
            let l = discover_probed(fixture("blank"), &ctx(Some("sdz")), &mut |n| {
                asked.push(n.to_string());
                answer.map(str::to_string)
            })
            .unwrap();
            assert_eq!(asked, ["sda"]);
            usable(&l, "sda").1
        };
        let unknown = Contents::Files(vec!["unknown contents (500 GB)".into()]);
        // wipefs found nothing.
        assert_eq!(probed(Some(r#"{"signatures": []}"#)), Contents::Empty);
        // A file system on the whole disk that the udev cache missed.
        assert_eq!(
            probed(Some(
                r#"{"signatures": [{"device": "sda", "offset": "0x3", "type": "ntfs", "label": "Photos"}]}"#
            )),
            Contents::Files(vec!["ntfs \"Photos\" (500 GB)".into()])
        );
        // A partition table the kernel did not read partitions from.
        assert_eq!(
            probed(Some(
                r#"{"signatures": [{"offset": "0x200", "type": "gpt"}, {"offset": "0x1fe", "type": "PMBR"}]}"#
            )),
            Contents::Files(vec![
                "a partition table (gpt) the system could not read (500 GB)".into()
            ])
        );
        // A signature without a type name.
        assert_eq!(
            probed(Some(r#"{"signatures": [{"offset": "0x0"}]}"#)),
            unknown
        );
        // The read failed, or the answer is not wipefs' JSON (an older
        // wipefs that prints nothing): never treated as empty.
        assert_eq!(probed(None), unknown);
        assert_eq!(probed(Some("")), unknown);
        assert_eq!(probed(Some("{}")), unknown);
        assert_eq!(
            (SIGNATURE_PROBE, signature_probe_args("sda")),
            (
                "wipefs",
                vec!["--no-act".to_string(), "--json".into(), "/dev/sda".into()]
            )
        );
    }

    #[test]
    fn windows_disks_are_never_offered() {
        let l = run("windows", Some("sdb"));
        // ESP + Microsoft reserved + NTFS + recovery.
        assert_eq!(
            reason_of(&l, "nvme0n1"),
            Reason::HoldsSystem(System::Windows)
        );
        // BitLocker volume only (GPT basic data), no ESP on that disk.
        assert_eq!(reason_of(&l, "sda"), Reason::HoldsSystem(System::Windows));
        // Legacy MBR install: NTFS with the boot flag.
        assert_eq!(reason_of(&l, "sdc"), Reason::HoldsSystem(System::Windows));
        assert_eq!(reason_of(&l, "sda").key(), "holds_windows");
        assert!(reason_of(&l, "sda").text().contains("Windows"));
    }

    /// An internal SSD that Windows formatted for files: Microsoft
    /// reserved + NTFS, no EFI system partition (field report 0.3.1).
    fn windows_data_ssd() -> String {
        let part = |n: u32, size: u64, ty: &str, fs: Option<&str>| {
            serde_json::json!({"name": format!("nvme1n1p{n}"), "type": "part", "size": size,
                "tran": "nvme", "rm": false, "hotplug": false, "rota": false, "ro": false,
                "pttype": "gpt", "parttype": ty, "partlabel": null, "partflags": null,
                "fstype": fs, "label": null, "mountpoints": [null]})
        };
        serde_json::json!({"blockdevices": [{"name": "nvme1n1", "type": "disk",
        "size": 1_000_204_886_016u64, "model": "SSD", "tran": "nvme", "rm": false,
        "hotplug": false, "rota": false, "ro": false, "pttype": "gpt", "parttype": null,
        "partlabel": null, "partflags": null, "fstype": null, "label": null,
        "mountpoints": [null], "children": [
            part(1, 16_777_216, "e3c9e316-0b5c-4db8-817d-f92df00215ae", None),
            part(2, 1_000_186_000_000, "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7", Some("ntfs")),
        ]}]})
        .to_string()
    }

    fn looked(look: Option<Look>) -> Vec<Assessed> {
        discover_looked(
            &windows_data_ssd(),
            &ctx(Some("sdz")),
            &mut |_| None,
            &mut |p| {
                assert_eq!(p.name, "nvme1n1p2", "only the NTFS partition is looked at");
                look
            },
        )
        .unwrap()
    }

    #[test]
    fn a_windows_formatted_disk_without_files_is_empty() {
        let (_, contents) = usable(&looked(Some(Look::Empty)), "nvme1n1");
        assert_eq!(contents, Contents::Empty);
        assert!(!contents.will_erase_files());
    }

    #[test]
    fn a_windows_formatted_disk_with_files_warns_but_is_no_system() {
        let (_, contents) = usable(&looked(Some(Look::Files)), "nvme1n1");
        let Contents::Files(v) = contents else {
            panic!("files must warn")
        };
        assert!(v.iter().all(|l| !l.contains("operating system")), "{v:?}");
        assert!(v.iter().any(|l| l.starts_with("ntfs")), "{v:?}");
    }

    #[test]
    fn a_reserved_partition_stays_windows_unless_looked_at() {
        // Could not look (or not looked at): Windows' disk, as before.
        assert_eq!(
            reason_of(&looked(None), "nvme1n1"),
            Reason::HoldsSystem(System::Windows)
        );
        // Windows itself found inside.
        assert_eq!(
            reason_of(&looked(Some(Look::Windows)), "nvme1n1"),
            Reason::HoldsSystem(System::Windows)
        );
        // With an EFI system partition it is Windows' own disk whatever
        // the look says.
        let mut v: serde_json::Value = serde_json::from_str(&windows_data_ssd()).unwrap();
        let kids = v["blockdevices"][0]["children"].as_array_mut().unwrap();
        let mut esp = kids[0].clone();
        esp["name"] = "nvme1n1p3".into();
        esp["parttype"] = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b".into();
        esp["fstype"] = "vfat".into();
        kids.push(esp);
        let l = discover_looked(
            &v.to_string(),
            &ctx(Some("sdz")),
            &mut |_| None,
            &mut |_| Some(Look::Empty),
        )
        .unwrap();
        assert_eq!(
            reason_of(&l, "nvme1n1"),
            Reason::HoldsSystem(System::Windows)
        );
    }

    /// Field report 0.3.3: a USB disk whose Windows was erased. Its EFI
    /// system, reserved and recovery partitions are still there; `looks`
    /// is what the EFI, data and recovery partitions hold.
    fn old_windows_usb(tran: &str, looks: [Option<Look>; 3]) -> Vec<Assessed> {
        let part = |n: u32, size: u64, ty: &str, fs: Option<&str>| {
            serde_json::json!({"name": format!("sdb{n}"), "type": "part", "size": size,
                "tran": null, "rm": false, "hotplug": true, "rota": false, "ro": false,
                "pttype": "gpt", "parttype": ty, "partlabel": null, "partflags": null,
                "fstype": fs, "label": null, "mountpoints": [null]})
        };
        let mut j = serde_json::json!({"blockdevices": [{"name": "sdb", "type": "disk",
        "size": 512_110_190_592u64, "model": "SSD", "tran": tran, "rm": false,
        "hotplug": true, "rota": false, "ro": false, "pttype": "gpt", "parttype": null,
        "partlabel": null, "partflags": null, "fstype": null, "label": null,
        "mountpoints": [null], "children": [
            part(1, 104_857_600, "c12a7328-f81f-11d2-ba4b-00a0c93ec93b", Some("vfat")),
            // A stale signature in the reserved partition changes nothing.
            part(2, 16_777_216, "e3c9e316-0b5c-4db8-817d-f92df00215ae", Some("ntfs")),
            part(3, 511_000_000_000, "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7", Some("ntfs")),
            part(4, 600_000_000, "de94bba4-06d1-4d40-a16a-bfd50179d6ac", Some("ntfs")),
        ]}, {"name": "sdz", "type": "disk", "size": 32_000_000_000u64, "model": "Stick",
            "tran": "usb", "rm": true, "hotplug": true, "rota": false, "ro": false}]});
        // macOS and many tools name the start partition so.
        j["blockdevices"][0]["children"][0]["label"] = "EFI".into();
        discover_looked(
            &j.to_string(),
            &ctx(Some("sdz")),
            &mut |_| None,
            &mut |p| match p.name.as_str() {
                "sdb1" => looks[0],
                "sdb3" => looks[1],
                "sdb4" => looks[2],
                _ => None,
            },
        )
        .unwrap()
    }

    #[test]
    fn an_erased_windows_on_a_usb_disk_is_no_system() {
        use Look::*;
        // Nothing on it at all: used without warnings.
        let l = old_windows_usb("usb", [Some(Empty); 3]);
        assert_eq!(find_system(&l[0].disk), None);
        assert_eq!(usable(&l, "sdb").1, Contents::Empty);
        // Start-up and recovery files left: files, no operating system.
        let l = old_windows_usb("usb", [Some(Files), Some(Empty), Some(Files)]);
        assert_eq!(find_system(&l[0].disk), None);
        let Contents::Files(v) = usable(&l, "sdb").1 else {
            panic!("files must warn")
        };
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(v.iter().all(|x| !x.contains("operating system")), "{v:?}");
    }

    /// A USB disk with an old archive (`fs`: `btrfs`, or `crypto_LUKS`).
    fn old_archive_usb(fs: &str, destroy: Option<&str>, label: &str) -> Vec<Assessed> {
        let j = serde_json::json!({"blockdevices": [{"name": "sdb", "type": "disk",
        "size": 62 * GB, "model": "Old", "tran": "usb", "rm": true, "hotplug": true,
        "pttype": "gpt", "children": [{"name": "sdb1", "type": "part", "size": 61 * GB,
            "pttype": "gpt", "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4",
            "partlabel": "alp-data", "fstype": fs, "label": label, "mountpoints": [null]}]},
        {"name": "sdz", "type": "disk", "size": 32 * GB, "model": "Stick", "tran": "usb"}]});
        let destroy: Vec<String> = destroy.into_iter().map(str::to_string).collect();
        let c = Context {
            destroy_archive: &destroy,
            ..ctx(Some("sdz"))
        };
        discover_looked(&j.to_string(), &c, &mut |_| None, &mut |_| None).unwrap()
    }

    /// "Find the best option" takes the empty disk and leaves an old archive
    /// alone, also when the archive is listed first.
    #[test]
    fn the_best_option_leaves_an_old_archive_alone() {
        use crate::inspect::best_option::{advise, seen};
        let c = ctx(Some("sdz"));
        let l = old_archive_usb("btrfs", None, "alp-pool");
        let alone = advise(&seen(&l, &c), None);
        assert_eq!(
            alone,
            Default::default(),
            "nothing but the archive is there"
        );
        let j = serde_json::json!({"blockdevices": [
            {"name": "sdb", "type": "disk", "size": 62 * GB, "model": "Old", "tran": "usb",
            "pttype": "gpt", "children": [{"name": "sdb1", "type": "part", "size": 61 * GB,
                "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4", "partlabel": "alp-data",
                "fstype": "btrfs", "label": "alp-pool", "mountpoints": [null]}]},
            {"name": "sdc", "type": "disk", "size": 62 * GB, "model": "New", "tran": "usb"},
            {"name": "sdz", "type": "disk", "size": 32 * GB, "model": "Stick", "tran": "usb"}]});
        let l = discover_looked(&j.to_string(), &c, &mut |_| None, &mut |_| None).unwrap();
        assert_eq!(advise(&seen(&l, &c), None).main[0].archive, "sdc");
    }

    /// Two disks of one archive that is open now, as lsblk shows it: the
    /// mount point stands on the first disk only.
    fn open_pair(ours: Ours<'_>, destroy: Option<&str>) -> Vec<Assessed> {
        let disk = |name: &str, uuid: &str, at: serde_json::Value| {
            serde_json::json!({"name": name, "type": "disk", "size": 4 * TB, "model": "Disk",
            "tran": "sata", "pttype": "gpt", "children": [{"name": format!("{name}1"),
                "type": "part", "size": 4 * TB - GB, "partuuid": uuid,
                "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4", "partlabel": "alp-data",
                "fstype": "btrfs", "label": "alp-pool", "mountpoints": [at]}]})
        };
        let j = serde_json::json!({"blockdevices": [
            disk("sdb", "AAAA-1", "/run/alp/pool".into()),
            disk("sdc", "bbbb-2", serde_json::Value::Null),
            {"name": "sdz", "type": "disk", "size": 32 * GB, "model": "Stick", "tran": "usb"}]});
        let destroy: Vec<String> = destroy.into_iter().map(str::to_string).collect();
        let c = Context {
            ours,
            destroy_archive: &destroy,
            ..ctx(Some("sdz"))
        };
        discover_looked(&j.to_string(), &c, &mut |_| None, &mut |_| None).unwrap()
    }

    #[test]
    fn the_second_disk_of_the_open_archive_is_in_use() {
        let sys = std::env::temp_dir().join(format!("alp-open-pair-{}", std::process::id()));
        for d in ["sdb1", "sdc1"] {
            std::fs::create_dir_all(sys.join("fs/btrfs/8c6d/devices").join(d)).unwrap();
        }
        let ours = Ours {
            sys: Some(&sys),
            archive_parts: &[],
        };
        for destroy in [None, Some("sdc")] {
            let l = open_pair(ours, destroy);
            assert_eq!(reason_of(&l, "sdb"), Reason::InUse);
            assert_eq!(reason_of(&l, "sdc"), Reason::InUse);
            assert!(!reopenable(&l[1].disk), "not offered as an old archive");
            assert!(roles_if_archive_destroyed(&l[1].disk, &ctx(Some("sdz"))).is_empty());
        }
        std::fs::remove_dir_all(&sys).unwrap();
    }

    #[test]
    fn a_disk_of_this_systems_own_archive_is_never_destroyed() {
        let parts = ["BBBB-2".to_string()];
        let ours = Ours {
            sys: None,
            archive_parts: &parts,
        };
        // Closed: it can be opened again, but not destroyed.
        let l = open_pair(ours, Some("sdc"));
        assert_eq!(reason_of(&l, "sdc"), Reason::AlpArchive);
        assert!(reopenable(&l[1].disk));
        assert!(roles_if_archive_destroyed(&l[1].disk, &ctx(Some("sdz"))).is_empty());
        // An archive of another computer: as before.
        usable(&open_pair(Ours::default(), Some("sdc")), "sdc");
    }

    #[test]
    fn an_old_archive_is_usable_only_when_its_own_destroy_was_confirmed() {
        for fs in ["btrfs", "crypto_LUKS"] {
            for no in [None, Some("sdz"), Some("sda")] {
                let l = old_archive_usb(fs, no, "alp-pool");
                assert_eq!(reason_of(&l, "sdb"), Reason::AlpArchive, "{fs} {no:?}");
                // On USB: for a new archive, never for ALP-OS itself.
                let roles = roles_if_archive_destroyed(&l[0].disk, &ctx(Some("sdz")));
                assert_eq!(roles, [Role::Data]);
            }
            let l = old_archive_usb(fs, Some("sdb"), "alp-pool");
            let (roles, contents) = usable(&l, "sdb");
            assert!(roles.contains(&Role::Data));
            assert_eq!(
                contents,
                Contents::Files(vec!["an old ALP-Archive".into()]),
                "always named and warned about"
            );
            // Not a whole old archive: stays refused.
            let l = old_archive_usb(fs, Some("sdb"), "other");
            assert_eq!(reason_of(&l, "sdb"), Reason::AlpArchive);
        }
    }

    #[test]
    fn an_exfat_partition_never_makes_a_usb_disk_windows() {
        let part = |n: u32, ty: &str, fs: Option<&str>| {
            serde_json::json!({"name": format!("sdb{n}"), "type": "part", "size": 500 * GB,
                "pttype": "gpt", "parttype": ty, "fstype": fs, "mountpoints": [null]})
        };
        let j = serde_json::json!({"blockdevices": [{"name": "sdb", "type": "disk",
        "size": 512 * GB, "model": "SSD", "tran": "usb", "hotplug": true, "pttype": "gpt",
        "children": [
            part(1, "e3c9e316-0b5c-4db8-817d-f92df00215ae", None),
            part(2, "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7", Some("exfat")),
        ]}, {"name": "sdz", "type": "disk", "size": 32 * GB, "model": "Stick", "tran": "usb"}]});
        for (look, files) in [(Some(Look::Empty), false), (None, true)] {
            let l = discover_looked(
                &j.to_string(),
                &ctx(Some("sdz")),
                &mut |_| None,
                &mut |_| look,
            )
            .unwrap();
            assert_eq!(find_system(&l[0].disk), None, "{look:?}");
            assert_eq!(usable(&l, "sdb").1.will_erase_files(), files, "{look:?}");
        }
    }

    #[test]
    fn a_usb_disk_stays_windows_when_it_is_or_may_be() {
        use Look::*;
        for looks in [
            [Some(Files), Some(Windows), Some(Files)],
            // Could not look inside one of them.
            [Some(Files), None, Some(Files)],
            [None, Some(Empty), Some(Empty)],
            [Some(Files), Some(Empty), None],
        ] {
            let l = old_windows_usb("usb", looks);
            assert_eq!(find_system(&l[0].disk), Some(System::Windows), "{looks:?}");
            assert!(usable(&l, "sdb").1.will_erase_files(), "{looks:?}");
        }
        // Inside the computer the stricter rule stays.
        let l = old_windows_usb("sata", [Some(Files), Some(Empty), Some(Files)]);
        assert_eq!(reason_of(&l, "sdb"), Reason::HoldsSystem(System::Windows));
    }

    #[test]
    fn linux_disks_are_offered_only_with_the_erase_warning() {
        // Owner 2026-12-12: another operating system may be erased after
        // the warning screens; the contents line names it.
        let l = run("linux", Some("sdx"));
        for name in ["sda", "sdb", "sdc"] {
            let (_, contents) = usable(&l, name);
            assert!(contents.will_erase_files(), "{name} must warn");
            let Contents::Files(v) = contents else {
                unreachable!()
            };
            assert!(v[0].starts_with("an operating system ("), "{name}: {v:?}");
        }
    }

    #[test]
    fn the_boot_stick_is_never_offered() {
        let l = run("boot-stick", Some("sdb"));
        assert_eq!(l.len(), 3);
        assert_eq!(reason_of(&l, "sdb"), Reason::BootStick);
        assert_eq!(usable(&l, "sda").0[0], Role::SystemAndData);
        // A second USB disk: data only, never the system disk.
        assert_eq!(usable(&l, "sdc").0, vec![Role::Data]);
    }

    #[test]
    fn without_the_boot_stick_known_usb_disks_are_refused() {
        let l = run("boot-stick", None);
        // The stick is still caught: its root is mounted.
        assert_eq!(reason_of(&l, "sdb"), Reason::InUse);
        assert_eq!(reason_of(&l, "sdc"), Reason::StartStickUnknown);
        assert!(matches!(verdict_of(&l, "sda"), Verdict::Usable { .. }));
        // A boot disk name that is not in the list counts as not found.
        let l = run("boot-stick", Some("sdq"));
        assert_eq!(reason_of(&l, "sdc"), Reason::StartStickUnknown);
    }

    #[test]
    fn a_hot_plug_sata_disk_stays_inside() {
        let one = |tran: &str, rm: bool, hotplug: bool| {
            let j = serde_json::json!({"blockdevices": [{
                "name": "sdx", "path": "/dev/sdx", "type": "disk", "size": 1_000_000_000_000u64,
                "tran": tran, "rm": rm, "hotplug": hotplug, "rota": true, "ro": false}]});
            parse_lsblk(&j.to_string(), &[]).unwrap().remove(0)
        };
        assert!(one("sata", false, true).is_internal());
        assert!(one("nvme", false, true).is_internal());
        assert!(!one("sata", true, false).is_internal());
        assert!(!one("usb", false, true).is_internal());
        assert!(!one("", false, true).is_internal());
    }

    #[test]
    fn sd_cards_are_listed_with_a_role_or_a_reason() {
        let cards = ["mmcblk0".to_string(), "mmcblk1".to_string()];
        let mut c = ctx(Some("sdb"));
        // A card in the reader holds photos only.
        c.sd_cards = &cards;
        let l = discover(fixture("sd-card"), &c).unwrap();
        assert_eq!(l[0].disk.model, "Memory card");
        assert_eq!(usable(&l, "mmcblk0").0, vec![Role::Data]);
        c.sd_cards = &cards[1..];
        let l = discover(fixture("sd-card"), &c).unwrap();
        let names: Vec<_> = l.iter().map(|a| a.disk.name.as_str()).collect();
        // eMMC boot areas are not disks.
        assert_eq!(names, vec!["mmcblk0", "sdb", "sdc", "mmcblk1"]);
        // The kernel does not call mmcblk0 a card: built-in eMMC, inside
        // the computer (Live never erases it).
        let emmc = &l[0].disk;
        assert_eq!(emmc.transport, Transport::Emmc);
        assert_eq!(emmc.model, "Built-in memory");
        assert!(emmc.is_internal());
        let card = &l[3].disk;
        assert_eq!(card.transport, Transport::Mmc);
        assert!(!card.is_internal());
        let (roles, contents) = usable(&l, "mmcblk0");
        // Built in, so ALP-OS can be installed there too.
        assert_eq!(roles, vec![Role::System, Role::Data]);
        assert_eq!(
            contents,
            Contents::Files(vec!["vfat \"CAMERA\" (64 GB)".into()])
        );
        // USB card reader without a card.
        assert_eq!(reason_of(&l, "sdc"), Reason::NoMedium);
        // Write-protected card.
        assert_eq!(reason_of(&l, "mmcblk1"), Reason::ReadOnly);
    }

    #[test]
    fn a_disk_with_only_a_data_partition_is_usable_and_says_what_is_on_it() {
        let l = run("data-only", Some("sda"));
        let (roles, contents) = usable(&l, "sdb");
        assert_eq!(roles, vec![Role::Data]);
        assert_eq!(
            contents,
            Contents::Files(vec!["ntfs \"Photos\" (4 TB)".into()])
        );
        // 20 TB internal disk with an old ext4 backup: tens of TB fit in u64.
        let (roles, contents) = usable(&l, "sdc");
        assert_eq!(roles, vec![Role::SystemAndData, Role::System, Role::Data]);
        assert_eq!(
            contents,
            Contents::Files(vec!["ext4 \"backup\" (20 TB)".into()])
        );
        assert_eq!(l[2].disk.size_bytes, 20 * TB);
        // A partition lsblk could not name is listed for a blkid probe.
        let probe: Vec<_> = l[3].disk.partitions_to_probe();
        assert_eq!(probe, vec!["sdd1"]);
        let mut d = l[3].disk.clone();
        d.partitions[0].fill_from_blkid("DEVNAME=/dev/sdd1\nTYPE=BitLocker\nPART_ENTRY_NAME=x\n");
        assert_eq!(find_system(&d), Some(System::Windows));
    }

    #[test]
    fn alp_disks_are_never_erased_unasked() {
        let l = run("alp", Some("sdc"));
        assert_eq!(reason_of(&l, "sda"), Reason::HoldsSystem(System::AlpOs));
        // alp-data holds LUKS: the archive reason wins over "encrypted".
        assert_eq!(reason_of(&l, "sdb"), Reason::AlpArchive);
    }

    /// Owner 2026-12-30: any disk may be erased after the warnings, except
    /// the one ALP-OS runs from.
    #[test]
    fn an_old_alp_os_is_erased_only_when_named_and_not_running() {
        let stick = |d: &Disk| Disk {
            name: "sdc".into(),
            partitions: vec![],
            ..d.clone()
        };
        let sda = run("alp", Some("sdc"))
            .into_iter()
            .find(|a| a.disk.name == "sda")
            .unwrap()
            .disk;
        let at = |d: &Disk, boot: Option<&str>, named: &str| {
            let named = [named.to_string()];
            let c = Context {
                delete_os: &named,
                ..ctx(boot)
            };
            let sdc = stick(d);
            (
                assess(vec![d.clone(), sdc], &c),
                usable_if_os_deleted(d, &ctx(boot)),
            )
        };
        let refused = |d: &Disk, boot: Option<&str>, named: &str, why: Reason| {
            let (l, _) = at(d, boot, named);
            assert_eq!(reason_of(&l, "sda"), why);
        };
        let old = Reason::HoldsSystem(System::AlpOs);
        let (l, offered) = at(&sda, Some("sdc"), "sda");
        let (roles, what) = usable(&l, "sda");
        assert!(offered && roles.contains(&Role::SystemAndData));
        assert!(matches!(&what, Contents::Files(v) if v[0] == "an old ALP-OS system"));
        // Its archive is on the same disk: the screens name both.
        let mut both = sda.clone();
        let mut data = both.partitions.last().unwrap().clone();
        data.label = "alp-data".into();
        both.partitions.push(data);
        let (l, offered) = at(&both, Some("sdc"), "sda");
        assert!(offered);
        assert!(
            matches!(usable(&l, "sda").1, Contents::Files(v) if v[0].contains("system and its ALP-Archive"))
        );
        // Another disk was named; the running system; a disk in use; the
        // running system's disk is not known; its archive is this disk's.
        refused(&both, Some("sdc"), "sdb", old);
        refused(&both, Some("sda"), "sda", Reason::BootStick);
        refused(&both, None, "sda", old);
        assert!(!at(&both, None, "sda").1);
        let used = Disk {
            mounted: true,
            ..both.clone()
        };
        refused(&used, Some("sdc"), "sda", Reason::InUse);
        let own = Disk {
            own_archive: true,
            ..both.clone()
        };
        refused(&own, Some("sdc"), "sda", old);
        // Windows beside it: the warning would not say so.
        let mut windows = both.clone();
        let mut p = windows.partitions[0].clone();
        p.fstype = "BitLocker".into();
        p.label = String::new();
        windows.partitions.push(p);
        refused(&windows, Some("sdc"), "sda", old);
    }

    #[test]
    fn each_disk_says_what_it_is() {
        let mut d = Disk {
            name: "sda".into(),
            model: String::new(),
            size_bytes: 1,
            transport: Transport::Sata,
            removable: false,
            medium_out: false,
            plugged: String::new(),
            serial_end: String::new(),
            rotational: true,
            read_only: false,
            table: String::new(),
            fstype: String::new(),
            fs_label: String::new(),
            partitions: vec![],
            mounted: false,
            own_archive: false,
        };
        assert_eq!((d.kind(), d.long_term()), ("hdd", true));
        d.rotational = false;
        assert_eq!((d.kind(), d.long_term()), ("ssd", false));
        d.transport = Transport::Nvme;
        assert_eq!(d.kind(), "ssd");
        d.transport = Transport::Usb;
        d.rotational = true; // a USB hard disk is still a USB disk
        assert_eq!((d.kind(), d.long_term()), ("usb", false));
        d.transport = Transport::Mmc;
        assert_eq!(d.kind(), "card");
        d.transport = Transport::Emmc;
        d.removable = true; // util-linux before 2.41 says hot-pluggable
        assert_eq!((d.kind(), d.is_internal()), ("ssd", true));
    }

    #[test]
    fn windows_on_built_in_emmc_is_refused_like_on_any_internal_disk() {
        // The Windows laptop of the fixture, with eMMC instead of NVMe.
        let json = fixture("windows")
            .replace("nvme0n1", "mmcblk0")
            .replace("\"tran\": \"nvme\"", "\"tran\": \"mmc\"");
        let l = discover(&json, &ctx(Some("sda"))).unwrap();
        assert_eq!(l[0].disk.transport, Transport::Emmc);
        assert_eq!(
            reason_of(&l, "mmcblk0"),
            Reason::HoldsSystem(System::Windows)
        );
        // The same on a memory card: may be erased after the warning.
        let cards = ["mmcblk0".to_string()];
        let mut c = ctx(Some("sda"));
        c.sd_cards = &cards;
        let l = discover(&json, &c).unwrap();
        assert_eq!(usable(&l, "mmcblk0").0, vec![Role::Data]);
        // Blank eMMC takes the system, as every internal disk does.
        let json = fixture("blank").replace("sda", "mmcblk0");
        let l = discover(&json, &ctx(Some("sdz"))).unwrap();
        assert_eq!(usable(&l, "mmcblk0").0[0], Role::SystemAndData);
        // ALP-OS running from its own eMMC never offers that disk.
        let l = discover(&json, &ctx(Some("mmcblk0"))).unwrap();
        assert_eq!(reason_of(&l, "mmcblk0"), Reason::BootStick);
    }

    #[test]
    fn an_archive_disk_can_be_reopened_never_erased() {
        let with_label = fixture("alp").replacen(
            "\"partlabel\": \"alp-data\", \"partflags\": null, \"fstype\": \"crypto_LUKS\", \"label\": null",
            "\"partlabel\": \"alp-data\", \"partflags\": null, \"fstype\": \"crypto_LUKS\", \"label\": \"alp-pool\"",
            1,
        );
        let l = discover(&with_label, &ctx(Some("sdc"))).unwrap();
        let sdb = l.iter().find(|a| a.disk.name == "sdb").unwrap();
        assert_eq!(sdb.verdict, Verdict::NotUsable(Reason::AlpArchive));
        assert!(reopenable(&sdb.disk));
        assert!(reopenable_encrypted(&sdb.disk));
        // Without the pool's LUKS label: some other encrypted data.
        let l = run("alp", Some("sdc"));
        assert!(!reopenable(
            &l.iter().find(|a| a.disk.name == "sdb").unwrap().disk
        ));
        // An unencrypted pool member (Btrfs labelled alp-pool) too.
        let plain = fixture("alp").replacen(
            "\"partlabel\": \"alp-data\", \"partflags\": null, \"fstype\": \"crypto_LUKS\", \"label\": null",
            "\"partlabel\": \"alp-data\", \"partflags\": null, \"fstype\": \"btrfs\", \"label\": \"alp-pool\"",
            1,
        );
        let l2 = discover(&plain, &ctx(Some("sdc"))).unwrap();
        let sdb = l2.iter().find(|a| a.disk.name == "sdb").unwrap();
        assert_eq!(sdb.verdict, Verdict::NotUsable(Reason::AlpArchive));
        assert!(reopenable(&sdb.disk));
        assert!(!reopenable_encrypted(&sdb.disk));
        // The system disk is never an archive to reopen.
        assert!(!reopenable(
            &l.iter().find(|a| a.disk.name == "sda").unwrap().disk
        ));
    }

    #[test]
    fn an_unfinished_photos_disk_can_be_chosen_again() {
        // sdb prepared (alp-data) but never formatted: usable, with the
        // strong confirmation.
        let empty = fixture("alp").replacen(
            "\"partlabel\": \"alp-data\", \"partflags\": null, \"fstype\": \"crypto_LUKS\", \"label\": null",
            "\"partlabel\": \"alp-data\", \"partflags\": null, \"fstype\": null, \"label\": null",
            1,
        );
        let l = discover(&empty, &ctx(Some("sdc"))).unwrap();
        let sdb = l.iter().find(|a| a.disk.name == "sdb").unwrap();
        assert!(unfinished_archive(&sdb.disk));
        let (_, contents) = usable(&l, "sdb");
        assert!(contents.will_erase_files(), "strong confirmation");
        // lsblk's empty answer is not proof: a signature on the partition,
        // or one that cannot be read, keeps it an archive (K018-04).
        for answer in [
            None,
            Some(
                r#"{"signatures": [{"type": "btrfs", "label": "alp-pool"}, {"type": "crypto_LUKS"}]}"#,
            ),
        ] {
            let mut probe = |_: &str| answer.map(str::to_string);
            let l = discover_probed(&empty, &ctx(Some("sdc")), &mut probe).unwrap();
            let sdb = l.iter().find(|a| a.disk.name == "sdb").unwrap();
            assert!(!unfinished_archive(&sdb.disk));
            assert_eq!(sdb.verdict, Verdict::NotUsable(Reason::AlpArchive));
        }
        // With anything on it, it stays an archive.
        let l = run("alp", Some("sdc"));
        assert_eq!(reason_of(&l, "sdb"), Reason::AlpArchive);
    }

    /// An old ALP-OS disk that also holds half an archive: no word about its
    /// part from `lsblk` is not proof that nothing is there.
    #[test]
    fn a_part_lsblk_says_nothing_about_may_be_half_an_archive() {
        let disk = |name: &str, parts: serde_json::Value| {
            serde_json::json!({"name": name, "type": "disk", "size": 500_000_000_000u64,
                "model": "Old", "tran": "sata", "pttype": "gpt", "children": parts})
        };
        let part = |name: &str, label: &str, fs: Option<&str>, pool: Option<&str>| {
            serde_json::json!({"name": name, "type": "part", "size": 100_000_000_000u64,
                "pttype": "gpt", "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4",
                "partlabel": label, "fstype": fs, "label": pool, "uuid": fs.map(|_| "aa"),
                "mountpoints": [null]})
        };
        let list = serde_json::json!({"blockdevices": [
            disk("sda", serde_json::json!([
                part("sda1", "alp-state", Some("ext4"), None),
                part("sda2", "alp-data", None, None)])),
            disk("sdb", serde_json::json!([part("sdb1", "alp-data", Some("btrfs"), Some("alp-pool"))])),
        ]})
        .to_string();
        let half = |answer: Option<&str>| {
            let mut asked = Vec::new();
            let l = discover_probed(&list, &ctx(Some("sdc")), &mut |n| {
                asked.push(n.to_string());
                answer.map(str::to_string)
            })
            .unwrap();
            assert_eq!(asked, ["sda2"]);
            maybe_one_archive(&l[0].disk, &l[1].disk)
        };
        assert!(half(None), "a part that cannot be read");
        assert!(half(Some(r#"{"signatures": [{"type": "btrfs"}]}"#)));
        assert!(!half(Some(r#"{"signatures": []}"#)), "really empty");
    }

    #[test]
    fn an_unfinished_install_can_be_erased_again() {
        let unfinished = fixture("alp")
            .replacen(
                "\"partlabel\": \"esp\"",
                "\"partlabel\": \"alp-installing\"",
                1,
            )
            .replacen(
                "\"partlabel\": \"alp-state\", \"partflags\": null, \"fstype\": \"crypto_LUKS\"",
                "\"partlabel\": \"alp-state\", \"partflags\": null, \"fstype\": \"ext4\"",
                1,
            );
        let l = discover(&unfinished, &ctx(Some("sdc"))).unwrap();
        let (_, contents) = usable(&l, "sda");
        assert!(contents.will_erase_files(), "strong confirmation");
        // The power was cut before the last step only: the system works and
        // holds an index or photos, without encryption too. The last one
        // is a partition nothing could be read about.
        let with = |parts: &[(&str, &str)]| {
            let mut d = l
                .iter()
                .find(|a| a.disk.name == "sda")
                .unwrap()
                .disk
                .clone();
            let blank = d.partitions.last().unwrap().clone();
            d.partitions
                .extend(parts.iter().map(|(label, fstype)| Partition {
                    partuuid: String::new(),
                    label: (*label).into(),
                    fstype: (*fstype).into(),
                    ..blank.clone()
                }));
            assess(vec![d], &ctx(Some("sdc")))
        };
        for parts in [
            [("alp-index", "btrfs"), ("alp-data", "btrfs")],
            [("alp-index", ""), ("alp-data", "btrfs")],
            [("alp-index", "btrfs"), ("alp-data", "")],
            [("alp-index", ""), ("", "")],
        ] {
            assert_eq!(
                reason_of(&with(&parts), "sda"),
                Reason::HoldsSystem(System::AlpOs),
                "{parts:?}"
            );
        }
        usable(&with(&[("alp-index", ""), ("alp-data", "")]), "sda");
        // The mark alone is not enough: something encrypted stays greyed.
        let luks = fixture("alp").replacen(
            "\"partlabel\": \"esp\"",
            "\"partlabel\": \"alp-installing\"",
            1,
        );
        let l = discover(&luks, &ctx(Some("sdc"))).unwrap();
        assert_eq!(reason_of(&l, "sda"), Reason::HoldsSystem(System::AlpOs));
        // A finished system (ESP labelled esp): only once confirmed by name
        // (`an_old_alp_os_is_erased_only_when_named_and_not_running`).
        let l = run("alp", Some("sdc"));
        assert_eq!(reason_of(&l, "sda"), Reason::HoldsSystem(System::AlpOs));
    }

    #[test]
    fn an_old_start_mark_counts_only_on_a_plugged_in_disk() {
        let mut d = run("linux", Some("sdx"))
            .into_iter()
            .find(|a| a.disk.name == "sda")
            .unwrap()
            .disk;
        d.fstype = "iso9660".into();
        // Inside the computer: a mark from before its Linux was installed.
        usable(&assess(vec![d.clone()], &ctx(Some("sdx"))), "sda");
        // A start stick with a partition for its own files.
        d.transport = Transport::Usb;
        assert_eq!(
            reason_of(&assess(vec![d], &ctx(Some("sdx"))), "sda"),
            Reason::HoldsSystem(System::StartMedia)
        );
    }

    #[test]
    fn a_group_or_encryption_is_never_hidden_behind_another_signature() {
        let l = run("blank", Some("sdx"));
        let blank = &l[0].disk;
        let filled = |types: [&str; 2]| {
            let mut d = blank.clone();
            let list = types.map(|t| serde_json::json!({"type": t}));
            assert!(d.fill_from_wipefs(&serde_json::json!({ "signatures": list }).to_string()));
            d.fstype
        };
        for t in ["LVM2_member", "crypto_LUKS"] {
            assert_eq!(filled(["ext4", t]), t);
            assert_eq!(filled([t, "ext4"]), t);
        }
        assert_eq!(filled(["LVM2_member", "crypto_LUKS"]), "LVM2_member");
        assert_eq!(filled(["crypto_LUKS", "LVM2_member"]), "LVM2_member");
    }

    #[test]
    fn other_systems_and_groups_are_refused_and_encrypted_disks_named() {
        let l = run("others", Some("sdz"));
        let names: Vec<_> = l.iter().map(|a| a.disk.name.as_str()).collect();
        // loop, zram and the CD drive are not connected disks.
        assert_eq!(names, vec!["sda", "sdb", "sdc", "sdd", "sde", "sdf", "sdg"]);
        assert_eq!(reason_of(&l, "sda"), Reason::HoldsSystem(System::MacOs));
        assert_eq!(reason_of(&l, "sdb"), Reason::DiskGroup); // LVM
        assert_eq!(reason_of(&l, "sdc"), Reason::DiskGroup); // Linux RAID
        // LUKS: only after the warnings, so never as an empty disk.
        let sdd = l.iter().find(|a| a.disk.name == "sdd").unwrap();
        let Verdict::Usable { roles, contents } = &sdd.verdict else {
            panic!("{:?}", sdd.verdict)
        };
        assert!(roles.contains(&Role::SystemAndData));
        assert!(matches!(contents, Contents::Files(v) if v[0].contains("encrypted")));
        // With our archive's name on it, it may be a damaged archive.
        let ours = include_str!("../../tests/fixtures/lsblk/others.json").replacen(
            "\"fstype\": \"crypto_LUKS\", \"label\": null",
            "\"fstype\": \"crypto_LUKS\", \"label\": \"alp-pool\"",
            1,
        );
        let l2 = discover(&ours, &ctx(Some("sdz"))).unwrap();
        assert_eq!(reason_of(&l2, "sdd"), Reason::Encrypted);
        assert_eq!(
            reason_of(&l, "sde"),
            Reason::HoldsSystem(System::StartMedia)
        ); // another installer stick (hybrid ISO)
        assert_eq!(
            reason_of(&l, "sdf"),
            Reason::TooSmall {
                size_bytes: 16 * GB,
                needed_bytes: 32 * GB
            }
        );
        assert_eq!(
            reason_of(&l, "sdf").text(),
            "Too small: 16 GB, at least 32 GB needed."
        );
        // Internal 40 GB: a system disk next to data disks, not a single disk.
        assert_eq!(usable(&l, "sdg").0, vec![Role::System, Role::Data]);
    }

    #[test]
    fn an_archive_disk_must_be_above_the_minimum() {
        // sdf (USB, 16 GB): exactly the minimum is not enough (owner
        // 2026-11-29: "above 2 GB"), one byte less of minimum is.
        let at = |data_bytes: u64| {
            let mut c = ctx(Some("sdz"));
            c.limits.data_bytes = data_bytes;
            discover(fixture("others"), &c).expect("fixture parses")
        };
        assert!(matches!(
            reason_of(&at(16 * GB), "sdf"),
            Reason::TooSmall { .. }
        ));
        assert_eq!(usable(&at(16 * GB - 1), "sdf").0, vec![Role::Data]);
    }

    #[test]
    fn old_lsblk_output_with_strings_parses_the_same() {
        let l = run("old-strings", Some("sdb"));
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].disk.size_bytes, 500_107_862_016);
        assert!(!l[0].disk.removable);
        assert!(l[1].disk.removable);
        assert_eq!(reason_of(&l, "sda"), Reason::HoldsSystem(System::Windows));
        assert_eq!(reason_of(&l, "sdb"), Reason::BootStick);
    }

    #[test]
    fn broken_output_is_refused_with_the_installer_code() {
        for bad in ["", "not json", "{}", "{\"blockdevices\": 3}"] {
            assert_eq!(parse_lsblk(bad, &[]).unwrap_err().code, "ALP-INST-400");
        }
    }

    #[test]
    fn type_lists_hold_well_formed_upper_case_guids() {
        let all = [
            LINUX_SYSTEM,
            APPLE_SYSTEM,
            CHROMEOS_SYSTEM,
            OTHER_SYSTEM,
            GROUP_TYPES,
            &[ESP, BIOS_BOOT, MS_RESERVED, WIN_RECOVERY],
        ];
        for g in all.iter().flat_map(|l| l.iter()) {
            assert_eq!(part_type(g), PartType::Gpt((*g).to_string()), "{g}");
            assert_eq!(*g, g.to_ascii_uppercase());
        }
    }

    #[test]
    fn sizes_read_like_disk_labels() {
        assert_eq!(size_text(500_107_862_016), "500 GB");
        assert_eq!(size_text(4 * TB), "4 TB");
        assert_eq!(size_text(18_500 * GB), "18.5 TB");
    }
}
