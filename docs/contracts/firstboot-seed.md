<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Contract: installer → first boot hand-off

Source of truth: `alp_hw::firstboot::FirstbootSeed` (re-exported as `alp_core::firstboot`)
(`crates/alp-hw/src/firstboot.rs`). File: `paths().firstboot_seed`
(`/var/lib/alp/firstboot-seed.toml` on the installed `state` partition),
mode 0600, owner alpd.

## Why

In the beta the user confirms the pool (which disks, what protection) on the
installer's Confirm screen, before the node identity and the ledger exist.
The seed carries that confirmation to first boot, where `alpd` creates the
pool. Since 0.2.88 (setup v3, ADR 0034) every choice is made before
installing: the seed always has members, and on an install it is consumed
from the stick before the restart (rule 11). 0.2.87 (ADR 0032) wrote seeds
that say `archive = "choose"`; they are still read for one release
(rule 10).

## Example

```toml
format_version = 1
installer_version = "2026.10.17.1"
profile = "generic-x86_64"
protection_tier = "standard"
data_profile = "single"       # single | dup | raid1 | raid1c3 | raid10
metadata_profile = "dup"
usable_bytes = 240000000000
protection = "bit-rot-only"   # none | bit-rot-only | disk-failure
confirmed_at = "2026-10-17T09:30:00Z"
plan_digest = "<64 hex digits>"

[[members]]
by_id = "nvme-Samsung_SSD_970_EVO_S4EWNX0N123456"
serial = "S4EWNX0N123456"
size_bytes = 500107862016
partition_uuid = "1b4e28ba-2fa1-11d2-883f-0016d3cca427"
```

## Example: archive chosen at the first start (rule 10)

```toml
format_version = 1
installer_version = "0.2.87"
profile = "generic-x86_64"
protection_tier = "standard"
archive = "choose"
confirmed_at = "2026-12-01T09:30:00Z"
```

## Rules

1. First boot refuses an unknown `format_version`.
2. First boot discovers the disks again. If any member is missing, its
   serial or size differs, its partition UUID is not an `alp-data`
   partition, or `alp_hw::safety::check_member` refuses it, first boot stops
   with `ALP-INST-005` and writes nothing.
3. First boot rebuilds the `PoolPlan` from the rediscovered members plus
   `data_profile`, `metadata_profile`, `usable_bytes` and `protection`
   (added 2026-11-25: without them the plan, and so the digest, could not
   be rebuilt), recomputes the plan digest and requires it to equal
   `plan_digest`; then it writes
   `LedgerEvent::FirstBoot` followed by
   `LedgerEvent::OperationConfirmed { action: "create-pool", plan_digest }`
   (with `confirmed_at` in the payload) and builds the `Confirmed<PoolPlan>`
   from that entry.
4. The seed is deleted only after first boot completes; until then a reboot
   resumes first boot from it.
5. The installer creates the `alp-data` partition on every member (dedicated
   data disks too, with `image/install-layout/data-disk/`), so partition
   UUIDs are known and the members are `PoolMember::ExistingPartition`.
6. The TOML is written and read only by `FirstbootSeed::to_toml` and
   `FirstbootSeed::from_toml` (alp-hw).
7. The installer and first boot compute `plan_digest` with the single
   implementation in `alp-hw` (`PlanDigest`), so both get the same value.
8. Optional `reopen = true` (added 2026-11-25, `format_version` stays 1;
   absent means false, and the installer writes it only when true): the
   members are the `alp-data` partitions of an existing archive to open
   with the recovery words (`docs/plans/0.2.8-reopen-archive.md`), never
   formatted. The profile fields and the digest are computed as for a new
   pool, so rules 2 and 3 check the same disks; the pool record then takes
   the real profile from `btrfs filesystem df` after opening.
9. Rule 8 for an unencrypted archive (added 2026-11-29, ADR 0029; the seed
   format is unchanged): when every member holds Btrfs labelled
   `alp-pool` directly (no LUKS), first boot mounts it as it is, without
   recovery words, and records it with `encrypted = false`.

10. Optional `archive = "choose"` (added 2026-12-01, ADR 0032, CCR-F-01;
    `format_version` stays 1; absent means a seed with members as above):
    the install left the archive disks to be chosen at the first start,
    after the password. Such a seed has only `format_version`,
    `installer_version`, `profile`, `protection_tier`, `confirmed_at` and
    `archive`; a seed with `archive = "choose"` and any of `members`, the
    profile fields, `usable_bytes`, `protection`, `plan_digest` or `reopen`
    is refused, and so is any other `archive` value. Rules 2 and 3 apply
    only to a seed with members: first boot never builds a pool from a
    "choose" seed (`alp_storage::seed_check` refuses a seed without
    members). On the installed system the installer program
    (`alp-installer first-start`, run by alpd's `install/start` with
    `first_start`, only while the seed says "choose") plans the chosen
    disks again from a fresh discovery, checks the person's confirm token,
    erases only those disks (never the disk the system runs from), and
    writes a seed with members and `plan_digest` over the "choose" seed
    (written beside it and renamed, so a power cut leaves one or the
    other). From there rules 2 to 9 apply unchanged. "This disk": the
    member is the system disk's own `alp-data` partition, made by the
    install when the disk is big enough for both and still empty; the
    system disk is never repartitioned after the install.

11. Setup v3 (added 2026-12-05, ADR 0034, CCR-D-0034; the format is
    unchanged): installers no longer write `archive = "choose"`. Right
    after the install, still running from the stick, `alpctl live target
    prepare` (started by alpd in its own mount namespace) mounts the
    installed disk's `alp-state` over `/var/lib/alp` and runs the first
    boot of rules 2 to 9 there: it rediscovers the members, runs
    `safety::check_member`, recomputes the digest, makes the pool and the
    pool record, and deletes the seed (rule 4). It refuses a seed that says
    "choose" or `reopen` (an old archive is opened after the restart, as
    before), and a disk that already has a pool record or an index. A
    power cut in the middle leaves the seed, and the installed system's
    first boot resumes from it as before.

## The pool record (`/var/lib/alp/pool.toml`)

Written by first boot once the pool exists (`alp_live::pool::Record`, the
one writer and reader); no secret. `format_version = 1`, `fs_uuid`,
`data_profile`, `members` (partition UUIDs, lower case), optional
`member_names`. Optional `encrypted` (added 2026-11-29, ADR 0029;
`format_version` stays 1): absent means `true` (LUKS2 under the Btrfs, the
key in the index); written only as `encrypted = false` for a pool made
without encryption (protection `none` or `console`): Btrfs directly on the
`alp-data` partitions, same label, profiles and subvolumes, no key and no
recovery code. Any other value makes the record unreadable.
Optional table `[adding]` (added 2026-12-22, ADR 0058; `format_version`
stays 1) while a second disk joins or leaves: `part` (its partition UUID),
`name`, `step` = `copy` (it is the last of `members`; `data_profile` still
says how the first disk alone keeps everything), `check` (`data_profile` is
`raid1`, everything is read once more), `leave` (`members` is the first
disk alone) or `replace` (added 2026-12-23, ADR 0068: it takes the place of
a mirror's broken disk; `members` is the disk that has everything and the
word `replaced`, and `replaces` is the broken disk's name), and `missed`
(bool: the new disk was away or refused a write; absent reads as true).
Absent table: nothing is under way. An older ALP-OS ignores it; during
`replace` it finds one disk missing and opens the other read-only.
