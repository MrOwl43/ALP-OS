# 0096 — What the second outside review changed

- **Status:** accepted
- **Date:** 2026-12-27
- **Spec reference:** blocks 2 to 9

## Context

An outside review of the whole code gave 174 serious, 641 medium and 284
small findings. Each was checked against the code. It is fixed, or the reason
to leave it is written down; what would change a text or a look waits for the
owner's yes in the demo. Most fixes follow rules that were already there.
These choices are not obvious from the code alone.

## Decision

1. **Not known is its own answer.** A file, a list or a tool that could not be
   read is never "empty" or "none". Only a file that is not there counts as
   empty. Before something is erased, "not known" refuses.
2. **Uploads pause by a file.** alpd makes `/run/alp/uploads-paused`; nginx
   looks for it at every request. Before, alpd wrote a map and reloaded nginx,
   and the reload ended every running download after ten seconds.
   T-PAUSE-01 checks it with the real nginx.
3. **A damaged gallery backup does not keep the gallery closed.** An older one
   is tried; when none can be read, the gallery starts empty and the backup is
   kept beside it. The tries are counted for each backup by itself.
4. **An import without dates stops.** When the photo service does not say for
   too long when a photo was taken, the import stops and says so. Filing by
   the date of the file would put photos in the wrong month for good.
5. **An import compares with every copy it knows**, not only with the first.
6. **Disk tools have no time limit while they write.** A stuck look at a disk
   is given up; a tool that formats, copies or changes keys is waited for.
7. **The screen numbers its questions.** An answer to a question that was
   replaced since is dropped, and a control stays off until its answer came.

## Consequences

- Some faults that were silent are now told, mostly with texts that exist.
- Nothing of this ran on a real computer. Two archive disks, a power cut, a
  full stick and a card pulled out halfway have to be tried by hand.
