<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0.3 UX gate: every screen against demo 0.28

One line per screen of the demo's jump list (`JUMP` in `ALP-OS-Clickable-028.html`, plan 0.3
task L14). For the UX review before the 0.3 test build: open the screen on the real build and
the same screen in the demo, and tick the line only when everything it names matches. The demo
wins on looks, words and order; the spec and the ADRs win on behaviour (CLAUDE.md).
Screenshots: `docs/plan-0.3/screens/*.png` in the GUI repository (taken from demo 0.27; where
0.28 changed a screen, 0.28 is the reference).

Rules for every screen: British English; "ALP-OS Password" and "ALP-Archive" spelled so; no
"format", "erase", "driver" or "press" in texts (plan A4); one main button, bottom right;
Back bottom left where the demo has it; nothing changes on a disk before "Ready to set up";
light and dark both readable; text size 100, 125 and 150 % without cut words; right-to-left
mirrors.

| # | Screen (demo id) | Must match the demo |
|---|---|---|
| 1 | Check (`welcome`) | Title "Welcome to ALP-OS"; computer line with model, memory and rating "N / 10" with its word; Network, Appearance (Dark, Light), Language, Text size rows; "Nothing on this computer has been changed yet."; Continue. Rating below 2 says "not recommended". |
| 2 | Network (`network`) | Wi-Fi list, cable hint, "continue without internet"; missing-driver card for an unsupported chip. |
| 3 | Time and language (`city`) | One searchable city and time-zone chooser with the live clock and UTC offset; the zone found by itself marked "Recommended". |
| 4 | How to use (`where`) | Title "How do you want to set up ALP-OS and Archive?"; "Find the best option for me" (Recommended) first; Full installation, ALP-OS Live Archive, Restore; More options with ALP-OS Live Portable and inside-this-computer. |
| 4b | Install ALP-OS (`osdisk`) | "Step 1: ALP-OS"; disk cards with chips (Empty, Has Windows, Files found, Old archive, Not available); SSD recommended; scenario picture top right. |
| 5 | Install ALP-Archive (`disk`) | "Step 2: ALP-Archive", title "Where will your ALP-Archive be created?"; up to two disks; restore offer on an old archive; "system disks not connected" fold. |
| 5x | Second disk (`twodisk`) | Optional; second copy (mirror) chosen by default, "use all the space" as the other choice. |
| 5a | STOP (`hslide`) | Red-white frame, STOP hand; "You are about to DELETE all files on this hard disk."; Cancel and Continue; "make a backup first". |
| 5a2 | Last chance (`hslide2`) | "LAST CHANCE!"; both ticks required; slide, or hold Enter five seconds; "Why do we ask so many times?" help. |
| 5a3 | Deleting (`erasing`) | Progress with percent; "do not turn off or use this computer". |
| 5b | Restore password (`existing`) | Opens with the ALP-OS Password or the 12 recovery words (0.28; old archives keep 15). |
| 5b2 | Remember password? (`rpw`) | After opening with words: "Yes, I remember it" or "No, set a new one". |
| 5c | Restoring (`restoring`) | Steps (opening, settings, checking files), percent and GB restored; "keep the USB stick plugged in" when running from it. |
| 5d | Restored (`restored`) | "Everything came back"; password, phones and where ALP-OS runs now. |
| 5e | Restore failed (`restorefail`) | Plain reason, "Nothing was deleted", one next step; Try again and Choose another disk. |
| 6 | Encrypt? (`lock`) | Unencrypted is the default (open padlock, "Recommended for most homes"); "What happens next" box changes with the choice. |
| 7 | Read this (`confirmenc`) | Only when encrypting: only the password or the 12 words open it; lost both, nobody can recover it. |
| 8 | Name (`name`) | "Name your ALP-Archive"; Continue off until a name is typed; "You can change it later in Settings." |
| 9 | Password (`password`) | Two fields with Show; ticks "At least 8 characters" and "Both match"; Continue only when both are ticked (`alp_screen::password_rules`). |
| 10 | Words (`words`) | Only when encrypting: 12 words in order, numbered; "write them down". |
| 11 | Word check (`check`) | Three words asked, cannot be skipped (ADR 0048). |
| 12 | Ready (`summary`) | "Ready to set up"; every choice in plain words, each with Change; the only page that sends them. |
| 16 | Setting up (`build`) | Steps: preparing the disk, installing, creating the archive, starting the gallery; "keep plugged in". |
| 17a | All set up (`allset`) | Phone backup offer; Skip for now and Set up phone backup. |
| 17 | Phone (`phone`) | Same Wi-Fi note; ALP-Archive app (QR) and the photo app sign-in by hand; Skip for now. |
| 18 | Done (`done`) | "WELCOME HOME!"; padlock state; gallery starting note; Open Home. |
| H | Home (`home`) | Banner "All good" or "Needs a look"; tiles Gallery, Files, Phones, the ALP-Archive with OK and padlock chips; "System information" row System, Network, Disks; Lock bottom right; only real figures (`alp_screen::home_view`). |
| L | Lock screen (`locked`) | Clock and date, status, Disks and Phones tiles (what the owner hid stays hidden), password bar. |
| D | Disk manager (`diskmgr`) | Every disk with kind, size and role; disks ALP-OS uses cannot be changed; delete goes through STOP and LAST CHANCE. |
| F | Files (`files`) | Side list Favorites, Files from devices, Private > Secret folder (purple, dashed); Icons or List; sort, type, format, search; Import and Export; the gallery note (`alp_screen::files_view`). |
| I | Import (`import`) | Card found with count and size; "Files are copied, not moved. Nothing on the card is changed or deleted."; folder ticks; progress; where they went. |
| E | Export (`export`) | Choose in Files or Gallery, or filter by device, kind and words; target disk. |
| N | Notifications (`notes`) | Categories All, Network, System, Alerts, Access with counts; search; Show or Hide history; Clear; Save log to USB; Today and Yesterday groups (`alp_screen::notes_view`). |
| S | Settings (`settings`) | Groups System, ALP-OS, Disks, Advanced with the twelve tabs; About first, with the ALP-OS card (version, password, updates) and the ALP-Archive card (name, security chip); Done bottom right (`alp_screen::settings_tabs`). |
