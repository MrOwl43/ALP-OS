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

## Leads, by reading (none proven)

1. alpd's `podman exec` in `immich_restore.rs` `reset_admin_password` runs in alpd's own group, not in
   `user@50000.service`, for up to 180 s. Stopping the photo service does not end it, and it keeps the
   image store open.
2. A oneshot unit stopped while it is still starting skips `ExecStop=` (systemd.service(5)).
   `alp-immich-images.service` stops `user@50000.service` only there, so a stop in those seconds leaves
   the manager running on mounts that `ExecStopPost=` then detaches. Moving the two lines to
   `ExecStopPost=` needs a VM run first.
3. alpd started the photo service again ("was not running; starting it") while Start over or encrypting
   was closing the disks, when the screen read the state at that moment. Fixed (`start_photos_if_idle`):
   a job in the slot keeps it down. Reading alone does not show that this was the holder.

T-SCREEN-04 now prints the units' states, these start and stop lines, and every process with a file on
a detached mount. The next failed run should name the holder. Do not force, kill or erase around it.
