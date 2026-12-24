<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Contract: installed-system disk layout

Changed 2026-12-15 (0.2.89 field report): partition 8 is a new `ALP-REPORT`
drive, so reports and logs are kept on an installed disk too; `alp-data`
moves to 9. It has the Linux type: the start stick's own `ALP-REPORT` keeps
"Microsoft basic data", and that type is what tells the stick from an
installed disk (`alp_hw::inspect::is_start_stick`). Disks installed before
have no report drive; the writers then report "report drive not found" and
go on.

Source of truth: `image/install-layout/` (systemd-repart definitions).
Research: [docs/research/disk-layout.md](../research/disk-layout.md).
Decisions: ADR 0004 and ADR 0005 (owner: 1 GB ESP, Immich inside the system
image so 8 GiB slots, 64 GB single-disk minimum). Sizes are permanent per
machine once installed.

| # | Role | GPT type | Label at install | Size |
|---|---|---|---|---|
| 1 | ESP (systemd-boot + up to two UKIs) | `esp` | `esp` (`alp-installing` until the install is finished) | 1 GiB |
| 2 | root, slot 1 | `root` (x86-64) | `alp-os_<version>` | 8 GiB |
| 3 | verity, slot 1 | `root-verity` | `alp-os_<version>_verity` | 128 MiB |
| 4 | root, slot 2 | `root` | `_empty` | 8 GiB |
| 5 | verity, slot 2 | `root-verity` | `_empty` | 128 MiB |
| 6 | state (`/var/lib/alp`, `/etc` overlay upper) | `linux-generic` | `alp-state` | 2 GiB |
| 7 | index (encrypted secrets and settings, ADR 0011; LUKS2 made at the first start) | ALP-OS index `a3e1c6b2-5b7e-4f0a-9c1d-6b2f0e8a4d11` | `alp-index` | 1 GiB |
| 8 | report drive: hardware reports, boot and shutdown logs, diagnoses (FAT; 0.2.89) | `linux-generic` | `ALP-REPORT` | 64 MiB |
| 9 | data, single-disk machines only (dedicated data disks: `image/install-layout/data-disk/`) | `linux-generic` | `alp-data` | rest of disk |

Changed 2026-12-24 (audit I2): the definitions create the ESP with the label
`alp-installing` ("install not finished", ADR 0069), so it is there from the
first write of the table; the installer's last step renames it `esp`. A
finished disk is as before.

Rules

- Dedicated data disks: GPT with one `linux-generic` partition labelled
  `alp-data` (`image/install-layout/data-disk/`). The installer creates it
  on every data disk the user confirmed; after install, `alp-storage` uses
  the same definition for added or replacement disks. LUKS2 and Btrfs
  inside are created only by `alp-storage`. Without encryption (protection
  `none` or `console`, ADR 0029) there is no LUKS2: Btrfs labelled
  `alp-pool` sits directly on the partition.
- Pool members are `alp_hw::PoolMember`: an existing `alp-data` partition
  (created by the installer on any confirmed disk, or by `alp-storage` on a
  disk added later), or a whole new data disk during expansion/replacement. A member is
  identified by its GPT partition UUID (by-id names are for display only).
  `alp_hw::safety::check_member` refuses the system disk and any disk or
  partition holding the ESP, a root/verity slot, `alp-state` or `alp-index`
  (`ALP-STO-006`); `alp-storage` calls it right before writing.
- Pool subvolumes: `@archive`, `@snapshots`, `@system-backup` (spec block 4)
  and `@apps` (application databases; approved in ADR 0005), mounted under `/var/lib/alp-pool` (`paths().pool`).
- Slots are not called "A"/"B": systemd-sysupdate writes the version into
  the GPT label of the slot it fills and uses `_empty` slots as free.
  The stable identity of a slot is its GPT partition number; the root
  partition UUID comes from the image's root hash and changes with every
  update (`alp_hw::Slot`).
- The installer creates all partitions in one systemd-repart run. Slot 1 and
  its verity partition are filled during that run with the running system's
  own root and hash, block for block (`CopyBlocks=auto`; repart finds them
  behind `/` through dm-verity and keeps their partition UUIDs, which the
  start file looks for) and labelled `alp-os_<version>` /
  `alp-os_<version>_verity` (`%A`). Slot 2 stays `_empty`. Then `bootctl
  install` puts systemd-boot on the new ESP and the running start file is
  copied there as `EFI/Linux/alp-os_<version>.efi` (picked on the
  stick by the running `roothash=`: on its ESP, or on its `alp-boot` after an
  update in place; looked for before any disk is erased). systemd-sysupdate
  is for later updates only: it cannot read a partition as a source.
- The installed system runs no systemd-repart at boot (nothing changes the
  partition table after install).
- Versions are digits and dots only (e.g. `2026.10.16.1`); every image sets
  `IMAGE_VERSION` (block 1, needed by `ProtectVersion=%A`).
- `state` and data use `linux-generic` so systemd never auto-mounts or
  auto-unlocks them; `state` is found by its label (block 3 designs the
  early mount).
- Minimum disk: the system partitions need about 19.2 GiB (systemd-repart's
  own calculation). Installer minimums (hardware profile): 32 GB for a
  dedicated system disk, 64 GB for a single-disk machine (ADR 0005).
