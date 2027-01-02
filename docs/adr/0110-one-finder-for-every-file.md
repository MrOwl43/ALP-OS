<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# ADR 0110: One finder for every file

Status: accepted (demo 0.70, approved by the owner, 2027-01-02)

## Context

Files, Import, Export, the recycle bin, the Secret folder and the chooser of a photo each had their own
list, their own way to choose and their own questions to alpd. Demo 0.70 shows one finder in all of
them: a side menu, folders and a gallery by days, one way to choose, one line at the bottom.

An archive may hold terabytes: a million files and more.

## Decision

- **One question.** `filelist::Ask` says what is wanted (a place of the side menu, a folder, a search,
  filters, an order); `filefound::look` answers it for anything that is a list (`filefound::Rows`): the
  archive, its recycle bin, the open Secret folder, the last look at a disk.
- **A list is places, not files.** What a question finds is kept as one number of 8 bytes for each file:
  where its line stands in the lists on the disk. A page of 200 is read again at these places. 16 lists
  and 4 million places are kept at most; one that is gone is asked for anew (`files.changed`).
- **The gallery knows its height.** Its answer has every day with its number of pictures and one letter
  for the shape of each. So the screen lays out the whole archive before it has a single file, and the
  scroll bar tells the truth.
- **A choice is steps.** "All of this folder, without that file, with this tag" is a list of steps
  (`pick.rs`), and the last one about a file decides. The screen never holds the names of a large
  choice, and alpd counts it (`files/chosen`).
- **Folders are device, year, month, day.** The day is a folder with its whole date (`2026-12-10`), as in the
  archive's own folders (ADR 0051); the demo stops at the month, the owner asked for days (2027-01-02).
  Files without a day stand in "No date". The folders are only how
  the page shows the files; on the disk they stay where they are.
- **What the photo service keeps, it keeps.** A star, the Archive and the recycle bin of a photo are the
  photo service's own, so a phone sees the same. For files it does not know (documents, and photos it
  has not read yet), alpd keeps them in `files.marks` beside the lists. They go over to the photo service
  once it has read the photo.
- **Another name is a note.** Rename changes what the screen and an export call a file. The file on the
  disk keeps its name, as its place on the list and its checksum hang on it.

## Consequences

- `gallery/trash/list`, `gallery/trash/restore`, `media/import/sum` and `secret/find` are gone: the
  finder's own calls do the same.
- alpd reads the whole list once for each new question, as before. Scrolling does not.
- Deleting for good still needs the ALP-OS Password (ADR 0063), for the chosen files as for the whole bin.
  A choice is a set of steps, and what they stand for can change while the person slides and types. So the
  question carries a word for exactly the files it was about, and a bin that holds others by then deletes
  nothing.
- alpd's own bin counts its 120 days only by a clock that the network set: with any other clock nothing is
  old enough, and the days of a file begin at the first right clock. A computer that is never online keeps
  what is there until the person empties the bin.
- A choice that was made with smart search needs smart search again. When that does not answer it is an
  error: the names alone would find other files.
