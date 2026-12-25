# ADR 0081: The archive opens before the photo service's images unpack

Status: accepted (2026-12-25, a real computer's report: opening an old archive without encryption took very long, on an
SSD too).

Two causes, both found by reading the code; the times on a real computer are not measured yet:

- Setup's password started the unpack of the photo service's images (2.5 GB) onto the USB stick at once (ADR 0015,
  addendum 2026-12-14). Since 0.3 the archive's disk is picked before the password, so opening it came right after and
  read everything from the same busy stick. An archive with a disk of its own keeps these images on that disk, so the
  copy on the stick was made for one start only, although the images were often there already.
- After an old gallery came back, Immich was told to make every small picture and video again, because they were in the
  lost index. In an archive with a disk of its own they are on that disk.

Decisions:

- `unpack_after_archive`: after setup's password the images wait until no archive is being made or opened. They start
  90 seconds later when nobody opens one ("Later").
- `restore-has-pictures`, noted before the photo service starts: only what is missing is made again. An archive in a
  folder keeps the old way. Immich goes by its database, not by the files, so ALP-OS counts them first: when more than one
  in a hundred is gone, all are made again.

VERIFY on a real computer: the "unpacked in" lines and the time from the password to the gallery.
