# ADR 0091: Transfers wait for the disk once a group; Wi-Fi does not save power

Status: accepted (2026-12-26, a real computer's report: transfers take very long and use neither the disk nor the network
to the full). Adds to ADR 0051 (import).

## What was found

- **Import** made every file safe on the disk by itself: the copy was synced, then the folder with its new name. A hard disk
  answers each of these in about 10 to 25 ms, a stick often slower, and nothing else was copied meanwhile. For photos of 3 MB
  that is about as long as the copying itself (reckoned, not measured on such a disk).
- **Wi-Fi**: iwd leaves a card's power saving as the kernel sets it. While a card sleeps, the router holds back what is sent
  to it. A phone's backup is sent to it.
- Hashing for export and import was made faster before (`fasthash`). It is not the limit any more.

## Decision

1. Import copies files into the staging folder until 256 MB wait, then: all copies synced (eight at a time, so the file
   system's journal is written once for several), each read back and named, every folder synced once, and only then the lines
   in the catalog and the notes. The order per file is the same as before: contents, name, lists. A power cut loses at most
   the group that was being copied; those files are imported again, none is noted that is not there.
2. When the person stops, what was copied by then is finished first, for at most 8 seconds, except a single
   very long video. When the disk fails after files got their names, the note about their folders stays, so they get on the
   list at the next try.
3. `PowerSaveDisable=*` in iwd's settings, also in the file that switches WPA3 off (it stands in place of the image's). A card
   that refuses it says so in the log and works as before (iwd, `netdev_disable_ps_cb`).

Not chosen: `syncfs` for each group. It also waits for everything the gallery writes, which took minutes on a busy disk
(report on 0.3.5).

## Consequences

- The count of files moves in steps of a group; the bytes go on moving.
- On a fast disk in a test machine the gain is small (300 photos of 3 MB: 393 MB/s before, 422 MB/s now). The gain on a hard
  disk or a stick, and that of the Wi-Fi setting, have to be measured on a real computer.
- A laptop on its battery uses a little more of it.
- Not changed: how fast a phone sends (its app decides), how the photo service works through new photos (one at a time), and
  that a hot computer gives the photo service one processor only.
