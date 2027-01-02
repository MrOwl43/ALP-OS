# ADR 0112: A phone by cable is a stranger

- Status: accepted
- Date: 2027-01-02

## Context

Demo 0.70 imports from a phone by cable, for who does not want the app: the phone stands among the disks
of Import, its owner allows it on the phone, and its photos go under the name of that phone in Files.
A phone is no disk. A program has to speak with it (MTP, or Apple's own way), and what it answers is
written by whoever made, or changed, the phone.

## Decision

- **alpd never speaks with a phone.** It reads what the kernel says about the plug, and no more: Apple's
  numbers for an iPhone, and a part that calls itself `MTP` for any other. So nothing has to try every
  USB device that is plugged in. Android offers that part from the start and leaves it empty until "File
  transfer" is chosen; a phone with its developer settings on is in the list only after that.
- **A unit of its own speaks with it**, `alp-phone@<bus>-<device>.service`, as a user without rights, and
  shows the phone's files at `/run/alp/phone/<bus>-<device>`. alpd starts it when a person opens this
  phone on the Import page, never by itself, and ends it when the phone is gone.
- **alpd looks before it reads.** The place must be a FUSE mount with `ro`, `nosuid`, `nodev` and
  `noexec`. Anything else is an error, not a phone.
- From there on a phone is read like any disk: names without following links, dates by ExifTool in its
  locked unit, every copy compared with the original.
- **Until its owner allows it, a phone shows nothing.** The unit tries again by itself, the page says what
  to do on the phone and asks every 2.5 s. An answer takes 4 s at most; a phone that hangs holds nothing.
- Of an iPhone only `DCIM` is read. Beside it are databases, not photos.
- "Whose phone?" is a note beside the photos (ADR 0077), as when photos are moved to a phone in Files. The
  choice is kept for the next time. The Secret folder keeps no such note.
- A phone keeps its number for alpd while alpd runs, also when it is pulled out and plugged in again: a
  copy that was cut off goes on, and what was copied is not copied twice.

## Consequences

- The image needs the programs, the user and the unit. **Until they are in it, no phone is offered by
  cable**: one line in `cable.rs` (`OFFERED`) decides it, and a test holds it to the unit in the image.
- Photos that an iPhone keeps only in iCloud are not on it. The "?" says so.
- Only real phones can prove it: see the tests in the hand-back of this build.
