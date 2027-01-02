<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# ADR 0111: A pasted file is shown twice and kept once

Status: accepted (demo 0.70; the owner asked for these on 2027-01-02)

## Context

Demo 0.70 has "New folder", "Copy" and "Paste" in Files. The folders the finder shows are not folders of the disk: they come from each
file's device and day (ADR 0110). A choice can be hundreds of thousands of files and terabytes.

## Decision

- A folder of the person's own is a note in the index: its number and its path from the archive's top. It shows where it was made, also
  while it is empty. Folders can be made and files pasted under "All files" and under a device. The other places (Favourites, a tag, a
  kind of file) only show some of the files, so they have neither.
- Pasting notes that a file stands in a folder as well. Nothing is written a second time: a paste takes no room and is done at once. The
  finder shows the file again, with a number of its own, so it can be chosen there alone.
- It is one file. A star, a tag, a new name or a move to the Secret folder is about the file and shows in both places. An export, a
  background and every count take it once. In the gallery and in a search it shows once.
- Deleting it in the folder it was pasted into takes it out of that folder only. Deleting it in its own folder puts the file into the
  recycle bin, and it is gone from the other folders until it is restored. A folder of the person's own goes with what was pasted into
  it, and "Undo" brings both back.
- Pasting a folder pastes its files, not the folder.
- At most 65,535 folders and 200,000 pasted files. Beyond that the person is told; nothing is left out quietly.

## Consequences

- The notes are lines of `files.marks`, the book that has the stars and names already, so they are read, kept and cleaned up with them.
  When a file is deleted for good or becomes secret, its lines go too.
- The index is on the computer's own disk, not on the archive's. An archive that is opened on another computer has its files in their
  device and day folders, without the person's own folders, as it has no stars of documents and no new names there either.
