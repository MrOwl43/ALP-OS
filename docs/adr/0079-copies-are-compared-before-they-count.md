# ADR 0079: Copies are compared before they count

Status: accepted (2026-12-24, from an outside test report).

## Problem

Export noted a file as copied once it was written, and believed its list even when the copy on the disk had been
deleted or changed. Import knew a file by name, size and date, so an edited photo with the same three was left out.

## Decision

- Export reads every copy back from the disk before it gets its name, and only then notes it, with the name it has
  there. A noted copy that is gone or has another size or date is made again. A different file under that name is kept
  and the photo copied beside it.
- Import also compares a number made from the start and the end of the file. Reading all of every known file would
  take as long as the import itself, so a change only in the middle, with the same name, size and date, is not seen.

## What this means

A photo that the person moved to another phone on the Files page is copied to its new folder at the next export; the
copy in the old folder stays, as export never deletes. Copies that an older version put under "Other phones" count.

Exports take longer. The first export after the update compares everything on the disk once.
