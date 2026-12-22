<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Start over: "the photo disks could not be closed" (open)

T-SCREEN-04 part C fails now and then (CI runs 50936844658 and 51023361098; 51040160476 passed).
Nothing is erased when it happens.

## What the logs show

`cryptsetup close alp-pool-0` says busy in all five tries, over 30 s. Both mappings have an open
count of 1 (Btrfs itself), no process lists a pool mount in its mountinfo, nothing else sits on the
mapping. So every normal mount of the pool was gone, and an open file or current folder on a mount
detached with `umount --lazy` kept the file system alive. Only `immich.rs` `unbind` detaches a mount
that leads there: `/var/lib/alp-store`, `/var/lib/immich` and the two folders under `/run/alp/immich`.
(`userhome.rs` is ruled out: a home left behind would hold `/run/alp/pool` itself, and its `umount`
would fail with "target is busy" before any `cryptsetup close`.) Who holds the file is not known.

## What was found (branch claude/0.3-bug-fixes)

Three ways the photo service kept the disks open after its units were "stopped". The first two were
shown with a user-level systemd in a sandbox, the third by reading:

1. **A stop while the unit is still starting skips `ExecStop=`** (systemd.service(5)).
   `alp-immich-images.service` stopped `user@50000.service` only there. Start over a few seconds after
   the archive opened (T-SCREEN-04 C resets about that soon) left the manager running and unpacking onto
   the disks. Now also in `ExecStopPost=`.
2. **A second start during a skipped start is merged into it.** After sign-in alpd started the images
   unit and right after it the archive, which wants the same unit. The first start was still checking its
   `ExecCondition=` (no pool yet), so both ended as skipped. The photo service then ran, bound the image
   store itself, and nothing undid that bind. alpd no longer makes the first start when there is a pool.
3. **alpd's `podman exec`** (a new password for the photo service's owner) runs in alpd's own group, for
   up to 180 s, so no unit stop ends it.

All three are now covered in one place, whatever the units say: `immich::let_go`, called by the pool's
close. It stops the manager, ends what is left of the photo service's user ids, and unmounts each bind
the plain way. A bind that stays busy is an error with its name, never detached. Tried with memory file
systems and a process of a container's user id that held a file: before, "target is busy"; after, the
bind goes and the stand-in pool closes.

**Not proven:** that one of these was the holder in the two failed CI runs. Their logs show no process
and no mount, and only a VM run can tell.

## The VM test that decides it

T-SCREEN-04 part C, 20 times, with the reset sent as soon as
`systemctl show -p ActiveState --value alp-immich-images.service` says `activating` after the sign-in
(at the latest 10 s after the archive opened). Before the fix some runs end in "could not be closed";
after it none may. If one does, its `S4-HOLD` lines name the holder. Do not force, kill or erase around it.
