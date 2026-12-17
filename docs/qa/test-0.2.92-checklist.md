# Laptop test checklist: ALP-OS 0.2.92

One pass covers every fix from the 0.2.89 report. Work top to bottom: part B starts from part A's
"Start over". Tick each box; for any ✗, take a photo of the screen and note the time.

**You need:** the stick written with `builds/0.2.92/ALP-OS-alpha-0.2.92-test.img.xz`, the USB photo disk,
your phone with the app from `builds/0.2.91/apk/` (install it over the current app), a watch.

## A. Running from the stick (Live)

1. Start
   - [ ] The start text keeps **one size and one font** from the first line to the setup screen.
2. Setup pages
   - [ ] Every page has **Back**, or **Cancel**, or a short line saying why you can't go back.
   - [ ] "Type 3 words back" has Back; it shows the **same** 15 words again.
   - [ ] The management password is called **ALP-OS Password**. The encryption pages say **Archive Lock
         Password (your ALP-OS Password)**.
3. Where the photos go
   - [ ] If the laptop's own disk holds no other system (no Windows), setup offers it as the archive disk.
         If it holds Windows, it is **not** offered. Note which one you saw.
   - [ ] Choose the USB photo disk for this test.
4. Phone step
   - [ ] Under **Advanced**: the remote access switch. Turn it on: password, then the relay address,
         then **Check Relay** (or Enter). Only after the relay answers can you press the check mark.
         An empty or wrong address says "Relay address invalid, try again."; five wrong ones switch it off.
   - [ ] Pair the phone. Settings > Phones lists it **once**, and only after it is fully connected.
5. Photo service
   - [ ] Write down the minutes from "setup done" to the gallery opening: ____ min (it was about 20).
6. Maintenance terminal
   - [ ] **Ctrl+Alt+Shift+T** asks your ALP-OS Password, then opens a text terminal.
   - [ ] Type `exit`: the normal screen comes back.
7. Shut down
   - [ ] The power menu says **Shut Down System**, then **Shutting down…** (never "Turn off" or
         "Switching off").
   - [ ] On the Mac, the stick's **ALP-REPORT** drive is **not empty**: it has the hardware report and logs.
8. Start over (from the stick)
   - [ ] **Delete everything and start over** erases, **restarts by itself** and opens **setup** (not
         the lock screen with no password).

## B. Installing

- [ ] Go through setup again and install to the laptop's disk, with photos on the **USB photo disk**.

## C. Installed computer (stick removed)

1. Start without the stick, USB photo disk plugged in
   - [ ] **No** "backup / recovery disk disconnected" warning. If it shows, photo it: it now names the
         disk it is waiting for.
   - [ ] Photo service after this restart: ____ min (it was several minutes).
2. Disks
   - [ ] Restart once more: the photo disk **opens by itself** (it used to stay locked).
   - [ ] Settings > Disk: each locked disk says **why** it is locked.
3. Network: Settings > Network > Address settings
   - [ ] Choose **Fixed address**, fill it in: it asks your ALP-OS Password, then a 2-minute countdown with
         **Keep** and **Undo** appears. Press **Keep**. The phone still backs up.
   - [ ] Change it again and press **nothing**: after 2 minutes it goes back by itself.
4. Remote access turned on after setup
   - [ ] Restart the laptop: the switch is still on, the relay address is still there, and the text does
         not say "Off" (it says it starts when the archive is unlocked, or that it is on).
   - [ ] Turn remote access off, then on again in Settings: it warns **"Phones must be deleted and paired
         again"** before it changes anything.
5. Start over on the installed computer
   - [ ] It refuses and says to reinstall from the USB stick. Nothing is deleted.

## D. Phone

- [ ] At home on Wi-Fi: 10 photos and 1 video back up.
- [ ] Away (mobile data, Wi-Fi off): 10 photos and **1 video of at least 1 minute** back up. Note the
      time it took: ____ min. (Before, videos always failed.)

## After the test

- Send me the ticked list, the photos of anything that went wrong, and the two photo-service times.
- If the laptop ever shows a **blank screen** at start, photo it: a test saw this once and it did not
  come back.
