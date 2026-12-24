# ADR 0077: Photos stand under the phone that sent them

Status: accepted (owner, 2026-12-24, demo 0.42, without a new phone app).

## Problem

Files put a gallery photo under the phone its metadata names. Screenshots and photos from chats name none and
stood in "Other phones". The photo service does not keep who sent a photo.

## Decision

- nginx tells alpd of every upload as it begins (its number, and the phone's certificate or sign-in) and writes a line
  when it ended (number, length, time). When the gallery's list is read, a photo made at that moment with that size is
  that phone's. If two phones fit, none is taken. Whatever alpd answers, the upload goes on.
- The folder below the phone comes from the file name alone: Screenshots, WhatsApp, else Other. The phone's own folder
  names would need a new version of the app.
- Photos from before: if only one phone was ever connected, they are that phone's. With several nothing is guessed,
  also when two have the same name.
- What is not known stands in "Other files" until the person moves it to a phone or tags it. Nothing is moved, merged
  or deleted by itself, and the last change can be taken back.
- Only the place on the Files page changes. The photo, its file and the gallery stay as they are.

## What this means

- Places and tags are lines beside the gallery's list in the index. They are not in the settings kept on the archive
  (ADR 0041): on a new system disk the photos are all there, but places and tags have to be given again.
- Tags are those of the Files page; the gallery does not show them.
- Nothing of it is in a log: neither a file name nor who sent it.
