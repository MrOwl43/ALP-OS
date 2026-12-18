# Laptop test checklist: ALP-OS 0.2.93

One pass covers the fixes from the 0.2.92 report ("ALP-OS test 0.2.92.docx"). Work top to bottom.
Tick each box; for any ✗, take a photo of the screen and note the time. Keep the stick's
ALP-REPORT drive afterwards (it should now open on the Mac by itself).

**You need:** the stick written with `builds/0.2.93/ALP-OS-alpha-0.2.93-test.img.xz`, the USB photo
disk (and a second USB disk if you want to try the two-disk copy), your phone with the app from
`builds/0.2.93/apk/` (install it over the current app), a watch.

## A. First start and setup (Live)

1. Start
   - [ ] Photo or note: does the boot text still start big? (Cause not fixed yet; the new boot
         report lists the screen lines that will show why.)
2. Password pages
   - [ ] Enter in the first password field jumps to the next field; Enter on "type it again" does nothing.
   - [ ] A wrong password says "Wrong password, try again."
3. Where the photos go
   - [ ] **One** list of disks from the start (not USB-only first), with internal disks that hold no
         other system. Every page has Back or a short reason.
   - [ ] Under the list: **"Keep a second copy on another disk"**, off. With only one erasable disk it is
         greyed with a reason. (Optional, with two disks: turn it on, pick the second disk, the last page
         names both and asks you to slide.)
   - [ ] After choosing encryption, the formatting explanation and slide show **once** (no loop, no
         second window with the same title).
   - [ ] Setup starts even with **no internal disk** (the stick and a USB disk only).
4. Phone step
   - [ ] **Advanced** shows the remote access switch.
   - [ ] Pairing while the gallery is still starting: the phone says **"Photo Gallery is starting...
         please try again in a minute"**, with a Retry button (no endless loop).
5. Photo service
   - [ ] Minutes from "setup done" to the gallery opening: ____ min. It must open without a restart.
   - [ ] If you press **Restart gallery**, it comes back (no hang).

## B. After a restart

6. Restart from the screen.
   - [ ] Sign in once: the **photo disk opens** with that same password (no "locked" archive).
   - [ ] The gallery comes back by itself. If this is the first restart after setup, it may take about
         9 minutes once (the photo service unpacks onto the photo disk).
   - [ ] No false "let your password reopen the backup disk" message.
   - [ ] Away from home: switch and text agree (on = "on"), and the relay address is still there.

## C. Terminals

7. Hidden terminal: **Ctrl+Alt+Shift+T**
   - [ ] Asks the ALP-OS Password, then opens as a **window over the screen** (drag the title bar to move it).
   - [ ] Hide it; the same shortcut brings it back. `sudo -v` asks the password and works.
8. Settings > Terminal
   - [ ] Opens as a window, logged in as **alp-user** (`whoami`). `sudo` and `su` do not work.
   - [ ] `touch /etc/x` fails (read-only); `touch ~/x` works.
   - Not in this build yet (your 4 decisions, next build): ports 20000-20099 on the home network,
     the 10% size cap, and the Ctrl+Alt+F2 login fix.

## D. Start over and the report

9. Settings > Start over
   - [ ] After the restart, setup comes straight up (no lock-screen flash first). Wi-Fi is kept.
10. Plug the stick into the Mac
   - [ ] The **ALP-REPORT** drive opens by itself in Finder.
