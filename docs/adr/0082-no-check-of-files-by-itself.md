# ADR 0082: No check of all files begins by itself

Status: accepted (2026-12-25, the owner's decision). Replaces the monthly check of spec block 4 and ADR 0028, and the
compare after a power cut of ADR 0067.

The owner: the automatic check for broken files is cancelled and does not exist for now; Settings has an option to check
the files instead.

Decisions:

- Nothing reads all files unless the person presses "Check all my files" (Settings > Backup Disk > File integrity): not
  every month, not on an idle computer, not after a power cut. `scrub_interval_days` is gone from the profile.
- The card shows how far the check is, stops it, and says the result with its day. The check makes way for our own work
  on the disks and goes on after it. After "Stop" or a restart it stands still until the person presses again.
- A power cut is only noted (`pool-unclean`). The next check then reads from the beginning.
- Kept, because they make a second copy whole and are no check of the files: the repair of a mirror's disk that was away
  (ADR 0067), and the end of a copy to a second disk that missed something (ADR 0058), a job the person began.
- Kept: an export and an import read back what they copied (ADR 0079). They look at the new copies only, never at the
  files that are in the archive already.

What this costs: damage that comes slowly with a disk's age is found when a file is read or when the person checks. With
two disks a file that is read is still compared with its checksum and put right from the other disk. With one disk a
damaged file is noticed when it is opened. After a power cut the last seconds may be on one disk of two until then.
