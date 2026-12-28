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

## The same photo from a disk and from the phone (2026-12-28)

An import does not copy a photo again that a phone sent before: the very same bytes, read from the disk, and shown in the
gallery now (one in its bin does not count, one in its archive does). It is safe on the disk before the import counts it as
there. A photo service that does not answer is asked no more in that import, and the photos are copied. Left as they are: a phone that sends a photo after it was imported (the photo
service knows imported files only by their place, so it takes the photo), the moving half of a live photo, and another version
of a photo, such as JPEG instead of HEIC.
