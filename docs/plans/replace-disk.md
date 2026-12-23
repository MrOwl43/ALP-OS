<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Plan: replace a broken disk (T82, second half)

**Steps 1 to 8 are built (ADR 0068, 2026-12-23).** Where the trial proved this plan wrong, ADR 0068 holds: new photos have
one copy until their piece is moved (the table says two); packing needs `limit=..10` and never metadata; cleared error
counters need a sync. Step 9 (the screens) and
"Go on with one hard disk for now" (ADR 0068, second addendum) are built too. Open: T-MIRROR-02 on CI.

Read only; nothing was changed or run. "Checked" means I read it in the source of kernel v6.12 or btrfs-progs v6.14. The whole path still has to be proven by the loop test. "Good" is the disk that is left, "old" the lost one, "new" the replacement.

## 1. Recommended design

**In one sentence:** ALP-OS opens the good disk writable without the old one and lets the new disk join at once. It then moves everything that was mirrored on the old disk to good + new with the pausable balance of ADR 0058, and removes the old disk from the file system.

### Which btrfs way: `device add`, then `balance -ddevid=<old> -mdevid=<old>`, then `device remove <old>`

| | Add + balance by devid + remove | `btrfs replace` | Back to one disk, then add |
|---|---|---|---|
| Smaller new disk | Fine if the content fits | Refused: "target device is smaller than source device" (dev-replace.c:285) | Fine |
| New photos while copying | Two copies from the first minute | One copy: the target takes no new chunks until the end | One copy for the whole first pass |
| Pause, idle priority, restart | Existing unit and `tick` | No pause command; suspended only by unmount | Existing |
| Old disk returns later | New disk has its own devid and UUID, so btrfs drops the old one | **New disk takes over the old one's devid and UUID** (dev-replace.c:981-985), so btrfs cannot tell them apart | Safe |
| Unreadable sector on good | Stops at that chunk (EIO); see "skip" | Goes on past data errors, aborts on metadata errors | Stops |
| Load on the good disk | Reads and rewrites everything once | Reads only (faster) | Rewrites everything twice |

The identity row decides against `replace`. The price is that copying is slower and works the only good disk harder.

**Traps found:**
- **Never use `balance resume` here.** Resume adds `usage=90` to a balance without `convert` (volumes.c:3713-3730), so full chunks would be skipped silently. Cancel and start again, as `Way::One` does. The devid filter skips what is already moved.
- **`btrfs filesystem show` prints `size 0 used 0` for a missing disk** (progs filesystem.c:417). `grow::devices` therefore cannot show progress. Use `btrfs device usage --raw`, which `look.rs` already parses.
- **`device remove` is refused while a balance is paused** (only `device add` is allowed), so forget the balance first.
- **Identify the old disk as "path is not good or new", never as "MISSING".** The kernel clears the missing flag when a disk is plugged in again (volumes.c:934).
- **`diskadd::newest()` (highest devid) is wrong once devid 1 is the lost disk.** `archive_now()` has the same problem with `.first()`.

**Skip after an unreadable sector:** a restart always begins at the highest chunk, so one bad file would block everything below it. After EIO, read the highest chunk left on the old devid (`btrfs inspect-internal list-chunks`) and go on with `vrange=0..<its start>`. Everything else gets its second copy, and the state then says "some files cannot be read".

### Going writable, and the log
- **A remount cannot do it.** With a log present the kernel refuses ("mount required to replay tree-log", super.c:1307). The archive is closed and opened with the existing `diskadd::reopen()`; the gallery is away for a minute.
- **Replay on good alone is safe once two things hold:**
1. The record on the system disk no longer names the old disk. It is written and synced before the first writable mount.
2. Good is not the older copy.
- **Point 2 is a real gap today.** B drops out, the archive goes on with A, then A dies and B is back. The `pool-repair` note (ADR 0063) says only `needed`, not which disk missed writes. Replacing A would then make B's old state the truth. The note must name the partition, and replacing is refused when the disk that is left is the named one, or when the note has no name.
- **Single chunks:** with one writable device raid1 is not allowed, so new chunks become `single` (block-group.c:72-119), and only on good. With two, raid1 is chosen again. The join therefore happens inside `open`, before anything else can write. The final `-dconvert=raid1,soft -mconvert=raid1,soft` (today's `Way::Both`) converts what is left.
- **Invariant, as in ADR 0058: good holds everything at any moment.** Each chunk lacks at most one disk, so good alone stays mountable even if the new disk dies half way (the check is per chunk, volumes.c:7288).
- **When new photos can be saved:** right after the join, about a minute after the password.

### Keeping the old disk out
- **Encrypted:** it is never unlocked, because it is not in the record.
- **Not encrypted:** replace the general `btrfs device scan` with `scan --forget`, then a scan of new only. After mounting, check that only our paths are in use; otherwise close.
- **After `device remove`:** btrfs itself drops a disk whose devid and UUID are not in its metadata (volumes.c:1013).
- **ALP-OS never writes to or wipes the old disk.** If good dies during the copy, it may be the last rescue.
- **Fix `whole::of_archive`.** After a replacement the numbers are 1 and 3, so an old disk number 2 also counts as a member at a restore. For two-disk archives, accept only the UUIDs named in the newest member's system chunks (`dump-super -f`).

### The cases
| Case | Behaviour |
|---|---|
| Old disk broken but connected | Counts as lost (ADR 0065); offered |
| Loose cable, back before the start | Not offered: "It is connected again. Restart." |
| Back during or after | Ignored; an ordinary foreign disk. Can be erased and added later |
| Both disks healthy | Not offered. Way out: turn off, take one out, start, replace |
| New disk pulled out | As ADR 0058: waits, reopens, full check at the end |
| New disk dies | "Choose another hard disk" runs the same flow; the loop clears every devid that is not ours |
| Archive restored with a disk lost (`lost > 0`) | Still look-only; not part of this |

### Keys
- **Same as `lock_like_first`:** pool key in slot 0, password in slot 3, words in the slot they have on good. Each is tested before the disk joins.
- **Difference:** `words_slot` refuses while a change of the words is unfinished, and finishing it needs both disks, which is a dead end. Here, accept words that open the *committed* slot; `recovery_settle` finishes after the join.
- **Restart unlock:** lives only in the index, so nothing changes. **Secret folder:** files in the pool, so nothing changes; `reopen()` already shuts it.
- **The lost disk still opens with today's password and words**, also after a later password change. The page should say so.

### Record and power cuts
New `AddStep::Replace`. In memory `members = [good, new]`. In the file the second member is written as a name that never exists (`"replaced"`), with the new disk in `adding.part`. Older versions ignore the unknown step, find one disk missing and open read-only from good. Without this they would not open the archive at all.

| Cut | At the next start |
|---|---|
| While the new disk is erased or locked | Archive as before (read-only); start again |
| After the record, before the join | Good opens writable, new joins |
| While copying | Goes on; chunks already moved are skipped |
| New disk away at the start | Read-only from good, with `nologreplay` |
| After `device remove`, before the last record | Nothing left to move; the record is written |

At the end: record `raid1`, delete the repair note if it names the old disk, reopen once to drop `degraded`. If the new disk missed writes, use the existing `Check` step.

### Screens and API
- **No new route.** `archive/disk/add`, `/check` and `/retry` are reused; `GET` and the state gain `replaces: "<old name>"`. Cards, STOP, LAST CHANCE, words, password, progress and live panel are reused.
- **`leave` is not offered** for a replacement.
- **New texts, about ten:**
- Row: "Replace a hard disk", with "{old} is missing or broken. A new hard disk gets a full copy, and new photos are saved again."
- Title "Replace {old}?" and button "Replace hard disk".
- "{old} is not used any more, even if you connect it again. Keep it until copying is done. It still opens with your password and words: format it before you give it away."
- Done: "New photos are saved again. Copying has started."
- "Some files on {first} cannot be read. Everything else was copied."
- "Choose another hard disk".
- Two refusals: connected again; this disk misses the newest photos.
- One sentence in the ALP-STO-001 alert that points to Settings > Backup Disk.

### Where task 7a (scrub after an unclean stop) meets this
- **Build it on `poolcheck.rs`** (idle, resumable, already on main), not on `repair.rs`, which starts over each time. Two scrubs at once would turn the repair note into "failed", so let `repair.rs` hand its scrub to `poolcheck`.
- **The unclean mark** is set in `pool::open` and cleared in `pool::close`, the same functions as here. It is kept during a replacement; `waits_for_copy` already holds the check back until the end.

## 2. Steps (after the merge of main and M/audit-fixes-2)

1. **ADR**, next free number (0068 now): the decisions above. Update ADR 0058, 0063, 0065 and T82.
2. **`crates/alp-live/src/repair.rs`:** the note names the partition that missed writes; add the name to a note without one when it can be known.
3. **`crates/alp-storage/src/grow.rs`:** `Way::Replace(devid)` arguments with optional `vrange`; parser for `device usage`; "not ours" helper; `Facts.leaving`; `next` (move, convert, finish; never `Resume`).
4. **`crates/alp-storage/src/pool.rs`:** `open_replacing` (unlock both, targeted scan, writable `degraded,skip_balance`, check paths, `may_join`, join; otherwise read-only). Share the mount part with `open_without`.
5. **`crates/alp-storage/src/whole.rs`:** members by UUID.
6. **`crates/alp-live/src/pool.rs`:** `AddStep::Replace`, record mapping, `open_changing`, `is_degraded` (writable + `degraded` is intended here).
7. **`crates/alp-live/src/diskadd.rs`:** `refusal`, `add` (prepare as mapping 2 and close it, then record, then `reopen`), `tick`, `finish`, `copy_cli`; replace `newest()`.
8. **`crates/alp-core/src/live_api_disk_add.rs`, `live_api.rs`:** `replaces`, refusals, alerts; every match on `AddStep::Copy`.
9. **`crates/alp-screen/src/add_disk.rs`, `add_disk_view.rs`, `ui/live/i18n/en.json`:** the texts.
10. **Tests and `docs/qa/0.3-add-disk-tests.md`.** The unit file and code ALP-STO-128 stay as they are.

The `replace_disk` stub in `lib.rs` stays: the whole trait is unused stubs.

## 3. Tests

- **Unit:**
- `next` over all states; `Resume` never appears for a replacement.
- The record as an older version reads it.
- Refusals: connected again, older copy, note without a name.
- Devid 1 lost as well as devid 2.
- Words with an unfinished change; no secret in a command line.
- `of_archive` with numbers 1, 3 and an old 2.
- **Loop test** (`grow_loop.rs`; its guard must allow a third mapping):
- Lose each disk in turn, replace with a smaller one, write during the copy, compare every file, then read from the new disk alone.
- Log present at the start; pause and restart; about 14 power cuts.
- New disk dies half way, then another one.
- Old disk back during and after: never used, its bytes unchanged.
- Damaged data on good: everything else is mirrored.
- Encrypted variant.
- **VM, `tests/vm/t-mirror-02.sh`** (built from T-MIRROR-01): encrypted mirror, disk 2 gone, replace through the API with disk 3, write a file, cut the power half way, start with disk 2 connected again, finish, start with disk 3 alone, compare checksums.
- **Only real disks can show:** hours per terabyte and the load on the good disk, USB bridges that reset, disks that answer slowly instead of failing, closing an encrypted mapping whose disk vanished.

## 4. Risks

- **The good disk fails during the copy.** This is the largest risk, and this method works it harder than `replace` would. Hence "keep the old disk".
- **Almost full archive:** the first disk needs a little free room. Deleting works once the new disk has joined.
- **Unreadable files are not named** in this version, and the replacement does not end until they are gone.
- **Old databases without checksums** (`+C`): a wrong copy is not noticed (open point of ADR 0063).
- **A drop under about 5 s before a power cut** leaves no note, so the "older copy" guard cannot see it.

**Not verified:**
- The devid balance on a degraded 6.12 mount, by running it.
- That `list-chunks` lists a missing disk's chunks, and that `dump-super -f` prints the member UUIDs (inferred from the print code).
- Which udev btrfs rule the image has.

## 5. Questions for the product owner

1. **No new disk at hand: may ALP-OS save new photos on the one disk that is left?**
 - A: No, only viewing until a new disk is connected.
 - B: A button "Go on with one hard disk for now". Phones back up again at once, with one copy; the old disk can then only return as a new, erased one.
 - *Recommendation: A in the first version, B right after it. It uses the same opening code, and buying a disk can take days.*
2. **A disk that gives warnings but still works:**
 - A: Explain: turn off, take it out, replace.
 - B: Replace it while both are connected. Safer for the files, but more to build and test.
 - *Recommendation: A now.*
3. **The only disk left is the one that missed the newest photos:**
 - A: Refuse to replace; viewing and copying out still work.
 - B: Allow it after a clear warning that the newest photos are lost.
 - *Recommendation: A. It is rare, and a wrong yes loses photos.*

### Critical Files for Implementation
- crates/alp-storage/src/grow.rs
- crates/alp-storage/src/pool.rs
- crates/alp-live/src/diskadd.rs
- crates/alp-live/src/pool.rs
- crates/alp-live/src/repair.rs

Skipped on purpose: replacing with both disks connected, going back to one disk during a replacement, naming unreadable files, and making a restored look-only archive whole again. The risk to know: until the loop test passes, the core btrfs sequence is read from source, not proven.

## 6. Tried on virtual disks (2026-12-23, kernel 7.0.14, btrfs-progs 6.14, not encrypted; replace-proof.sh)

- The whole sequence (log present, degraded writable open, add a smaller disk, new files during the move, pause, cancel,
  start again, old disk connected again, `device remove <old>`, `raid1,soft`, scrub) works for lost disk 1 and lost disk 2.
  Afterwards the new disk alone has every file, the old disk is byte for byte unchanged, and the archive opens without
  `degraded` while the old disk is connected. Confirmed too: remount rw is refused with a log; `device remove` is refused
  while a balance is paused; `list-chunks` lists the lost disk's chunks; `dump-super -f` names the members' `dev_uuid`.
- FAILED 3 of 3: lost disk 1, 800 MB disks, data and metadata moved in one balance: metadata ENOSPC in the transaction, the
  file system was forced read-only. Moving metadata first (`balance -mdevid=<old>`, then `-ddevid=<old>`) passed on the
  same disks, and so did 3 GB disks with either order. So: move metadata FIRST, and check for room before every start as
  ADR 0058 item 12 does. Loop test: add a nearly full archive for both lost disks.
- Not tried: kernel 6.12, encryption, a new disk dying half way, damaged data on the good disk, real power cuts.

## 7. Owner's decisions (2026-12-23)

- **"Go on with one hard disk for now": YES** (question 1, option B). Built right after the first version of replacing, on
  the same opening code. One copy of each photo until a new disk is added; say so before the press and in the state.
- **Smaller new disk:** allowed. The archive's largest size is then the smaller disk's. WARN TWICE: (1) while choosing the
  disk, on that disk's card or right under it, before Next; (2) again on the confirmation page, before the password.
  Both name the numbers: size now, size after, and how much of it is already used. No warning for a disk of the same size
  or larger. Goes for "Add hard disk" too, if its pages do not already say it in both places (same code).
- Told to the owner, no objection: question 2 = A (a disk that only warns: take it out, then replace), question 3 = A
  (refuse when the disk that is left missed the newest photos).
