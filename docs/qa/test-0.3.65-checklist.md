# Laptop test checklist: ALP-OS 0.3.65

What is new since 0.3.6: the fixes of the second outside review and of the 0.3.6 audit. Most change what
happens when something goes **wrong**, so this list pulls cables on purpose. Work top to bottom; tick each
box. For any ✗: take a photo of the screen, note the time, and save a report (it goes to ALP-REPORT).

**You need:** a stick written with `builds/0.3.65/ALP-OS-alpha-0.3.65-test.img.xz`, two USB disks that may be
**erased**, a stick or card with 200 or more photos and one video over 2 GB, your phone, a watch.

> Use copies of photos only. Parts C and D pull disks out while they are in use.

## A. Start and setup (about 20 minutes)

1. Start from the stick
   - [ ] The ALP-OS icon starts it; no black screen, no text that stays. Time to Welcome: ____ min.
   - [ ] Leave the stick in after installing and restart: the bottom bar shows **no** message that it runs from the stick.
2. Setup, encrypted, archive on USB disk 1
   - [ ] The disk list is right: names, sizes, and nothing is offered that holds your own system.
   - [ ] 12 recovery words are shown and three are asked back. Setup ends on Home with no error.
3. First gallery start
   - [ ] Photos opens by itself. Minutes from Home to the gallery: ____.
4. Restart, sign in
   - [ ] The archive opens with the same password. A wrong password says so.

## B. Phone (about 15 minutes)

5. Pair the phone
   - [ ] The code on both screens is the same; the phone shows as connected.
6. **Large video (new).** Start sending the video over 2 GB. While it runs, pair a second phone.
   Do not remove a phone now: that ends every upload, on purpose. No second phone: only check that the video arrives whole.
   - [ ] The upload goes on to 100% and does not start again from zero.
7. **Remove the phone (new).** Start sending photos, and remove the phone on the computer while it sends.
   - [ ] It is cut off at once: no more photos arrive. Pairing it again works.
8. Send 50 photos during an import (step 9)
   - [ ] The phone waits or goes on, and in the end all 50 are there once.

## C. Import and files (about 25 minutes)

9. Import all from the stick with 200 photos
   - [ ] The count is right, photos are under the month they were **taken**. Importing again adds none.
10. **Pull the stick out halfway (new).** Import other photos and pull the stick at about half.
    - [ ] It says that the import stopped. It does not say "done".
    - [ ] Put it back and import again: the rest comes in, none twice.
11. Export 100 files to USB disk 2, once to the end and once with the disk pulled out halfway
    - [ ] To the end: the count is right and the files open on another computer.
    - [ ] Pulled: it says it failed and does not say how many are safe when it cannot know.
12. Safely remove (Settings > disks)
    - [ ] While it works the buttons are off; then "can be unplugged now". If it fails, the reason stands on the
          button's line and the buttons work again.
13. Settings > Advanced > All files on this computer
    - [ ] Opens; the archive is look-only. "Allow changes" asks for the password and a slide.

## D. Disks and power (about 30 minutes)

14. **Pull the archive disk** while Photos is open
    - [ ] Within 10 seconds of leaving Photos, the bottom bar of every screen says the disk is away. Put it back: the
          archive opens again (or it says to restart).
15. Add USB disk 2 as a second copy
    - [ ] Shows its percent and then says that each photo is on two disks.
16. **Pull one of the two disks**, send 10 photos, put it back
    - [ ] It names the missing disk, photos still arrive, and it repairs the copy by itself. It never offers to erase it.
17. **Pull the plug** (battery out if you can) during an import, then start
    - [ ] It starts, the archive opens, the gallery is there. Import again: complete, none twice.
18. Settings > Backup Disk > File integrity > check all my files; press Stop, restart, start it again
    - [ ] Stop stops it, it does not start by itself, and the end says a result with its day.

## E. The rest (about 15 minutes)

19. Smart search: turn on, wait, search "dog" or "beach"
    - [ ] Says how many of how many photos were searched. Stop and start work.
20. Wi-Fi: join your 5 GHz and your 2.4 GHz network
    - [ ] Both join. If one does not, it does **not** blame the password unless the password was checked. Save the report.
21. Save the report to USB and open ALP-REPORT on the Mac
    - [ ] It opens, and your passwords and recovery words are not in it (search for them).
22. Start over, once **keeping** the archive, once **deleting** it
    - [ ] Both end on Welcome. Kept: your 12 words bring all photos back. Deleted: no archive is found.
    - Also fixed here: the old maintenance password could stay on the stick. You cannot see this on the screen; an
      automatic test checks it.

## Send back

The numbers of the ✗ lines, the photos, the two times from steps 1 and 3, and the report file.

Not to test: new versions. An installed computer cannot take one yet (it waits for the rescue stick, your decision
of 2026-12-23). A start stick can, but no release can be made: the update file (2.7 GB) is larger than GitHub takes (2 GB).
