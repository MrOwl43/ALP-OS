# ADR 0092: An unplugged archive disk is told everywhere, and what waits stays in the middle

Status: accepted (2026-12-26, the owner's decisions after a test of 0.3.5 on a real computer).

## An unplugged disk

In 0.3.5 the disk was pulled out while Files was open. Files still opened (the computer keeps what it read lately in
memory, and small pictures are on the system disk), and only Home and Settings said something. An archive in a folder of
a disk said nothing at all: only its mount was looked at, not the disk.

- When every disk of the open archive is away, the state says `archive.disk_away`, for both kinds of archive. The words no
  longer say that photos can be viewed. A two-disk copy that lost one disk keeps its own words.
- It stands in the middle of the bottom bar of every screen, with an X (the third exception to ADR 0083). Closed, it
  comes back only when the disk was back and went away again. A wrong password comes first on the lock page.
- After two looks (5 to 10 seconds) the photo service stops, for both kinds of archive, so that a phone is not told that a
  photo is saved. The computer remembers that (`/run/alp/archive-disk-gone`, plug.rs) until the archive is opened again, also when
  the disk is back before that: its mount stays dead. The unit's own condition keeps every start out meanwhile. A disk that
  was out and in again between two looks (a loose cable) counts as gone at once. It
  starts when the archive opens again. A one-disk archive that ALP-OS prepared opens by itself; the others need a restart, and say so.

Not covered: the gallery is a window of its own and does not show the bar's message. A photo sent in the last seconds
before the disk went away can be lost on this computer. Only a real disk proves the timing.

## No "server"

The owner: the word has no place on the screen. Texts say "computer", "DNS address", "the internet". The name of the
certificate that a phone lists ("ALPArchive home server") stays: phones that trust it know it by that name.

## The middle

Two causes made text jump aside. The scroll bar took 20 pixels from a page once its content grew past the window (the
list of networks), so the middle moved by half of it: on centred pages it now stands in the page's own margin. And
waiting lines were made as reading text, from the start edge: `Note::wait` is for them.

Checked by `waits_stay_in_the_middle` (the GTK display test).
