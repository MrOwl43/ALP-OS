# The screen goes away on Photos or Terminal (field report 0.2.86)

Status: fixed in 0.2.87 by design (web pages in their own process); the exact
trigger on the laptop is not proven yet. Date: 2026-12-01.

## What the owner saw

Installed 0.2.86 on an Intel laptop (ASUS X422U class), encrypted archive,
signed in. Photos opens the first time. Pressing Photos a second time (and
pressing Terminal) ends the graphical screen. The text screen
(`alp-live-screen`, via `OnFailure=`) takes tty1 with "Hardware report not
available." and stays: there was no way back short of a restart. The audit
lines show alp-screen.service starting and stopping again within ~14 s;
after `StartLimitBurst=4` in 300 s the unit failed for good.

So it is not a machine freeze: the screen's process (alp-screen, and with it
cage) ended, systemd restarted it a few times, then gave up.

## What is common to both buttons (evidence)

- Photos (`gallery.rs`) and Terminal (`advanced.rs`) are the only two places
  that load WebKitGTK pages, and both did it inside the alp-screen process.
  Nothing else on the screen crashed.
- WebKitGTK ends the program that hosts it, on purpose, when one of its
  helper processes does not start. In `ProcessLauncherGLib.cpp` of the
  `webkitglib/2.48`, `2.50` and `2.52` branches:
  `g_error("Unable to spawn a new child process: %s")`,
  `g_error("Failed to read pid from child process")` (the bubblewrap child
  died before it reported its pid) and `RELEASE_ASSERT(m_processID)`.
  `g_error` aborts. Upstream `main` has since turned these into warnings
  ("The child, or the sandbox around it, can fail to start after it was
  spawned"), which no Debian release ships yet. `BubblewrapLauncher.cpp`
  (2.50) has more `g_error` calls (seccomp filter, memfd).
- Every opening made a new web view with a new ephemeral network session,
  so every opening started new helper processes (web process, and for a new
  session also network work) inside alp-screen's own process. A second
  opening is a second chance to hit any of the fatal paths above.
- The unit had no memory ceiling and the default `OOMPolicy` (`stop`): a
  web process killed for memory would have stopped the whole screen too.

Found in the code while looking (real bugs, fixed):
- `gallery.rs`: a 401 or 403 answer was refused in `decide_policy`, then
  WebKit reported that refusal through `load-failed`
  (`FRAME_LOAD_INTERRUPTED_BY_POLICY_CHANGE`), and our handler turned it into
  "starting, trying again by itself" every 5 s, each try a new web view and
  web session. Not the crash, but a loop that built helper processes.
- `web-process-terminated` was not handled: a crashed page stayed blank.

## Not proven (guesses)

Which of WebKit's fatal paths fires on that laptop is not known; the
journal from the laptop would tell (see below). Candidates, most likely
first: a helper process (sandboxed with bubblewrap) not starting on the
second opening; a fault in WebKit's or GTK's GPU drawing path on the Intel
chip (DMA-BUF buffers; `Gdk-Message: Error 71 (Protocol error)` would show
it); memory. The VM tests never saw it: there the GPU is virtual, and the
parity checks ran against a mock alpd without the real gallery.

## The fix (0.2.87)

1. Photos and Terminal run in their own window process:
   `alp-screen --web gallery|terminal` (webproc.rs). The address and the
   session cookie go on its stdin (never on the command line). cage shows
   its window on top of the main one (checked with cage and grim locally)
   and shows the main window again when it ends. Whatever WebKit or GTK does
   in there, the main screen keeps running: if the window ends by itself,
   the main screen shows "Photos closed unexpectedly" with Try again.
   Exactly one web window at a time; one web view per window (Try again
   reloads the same view).
2. After a web window ended by itself, the next ones draw in a safe mode for
   as long as the screen runs: `WEBKIT_DMABUF_RENDERER_FORCE_SHM=1`,
   `WEBKIT_SKIA_ENABLE_CPU_RENDERING=1` (both read in WebKit's
   `AcceleratedBackingStore.cpp` / `WebProcessGLib.cpp`, `main`; present in
   the 2.52 library's strings), hardware acceleration policy `NEVER` and
   WebGL off (WebKitSettings API, webkit6 0.6.1).
3. A crashed web page inside the window shows our own page, never a blank.
4. `alp-screen.service`: `MemoryMax=1536M` and `OOMPolicy=continue`
   (systemd.service(5), v257: the default `DefaultOOMPolicy=stop` would stop
   the whole unit after a kernel OOM kill of one of its processes). The
   image ships no systemd-oomd.
   **Does not work as meant (CI run, 2026-12-01):** the unit has
   `PAMName=alp-kiosk` with `pam_systemd`, so logind moves cage and
   alp-screen into the session scope (`user-<uid>.slice/session-N.scope`);
   the unit's own cgroup held 1.6 MB (the PAM helper). The ceiling and the
   policy must go on the session scope. Options: `pam_systemd`'s session
   limits (`systemd.memory_max`, set with `pam_set_data` by an earlier PAM
   module, pam_systemd(8) v257; no stock module does this), or root sets it
   once the scope exists (`systemctl set-property --runtime session-N.scope
   MemoryMax=...`, e.g. from an `ExecStartPost=+` script); whether a scope
   made by logind takes `OOMPolicy=` is still to check. Open.
5. The text screen offers the normal screen back: "To bring the normal
   screen back, type s and press Enter." (`alpctl live screen-back`:
   `systemctl reset-failed alp-screen.service`, then
   `systemctl --no-block start alp-screen.service`; alp-screen.service now
   has `Conflicts=alp-live-screen.service`, so starting it ends the text
   screen.)

## Tests

- `tests/vm/t-screen-02.sh` (CI, installed group): real install, TPM,
  encrypted pool, real Immich; the real screen unit signs in, opens Photos
  three times and Terminal three times (Home in between) and checks one web
  window each time talking to 8412 / 8413, the same main process, no
  restart, alpd answering, the memory ceiling set and never hit, no web
  window that stopped by itself; then makes the screen give up and types
  "s" and Enter on the VM keyboard: the screen comes back.
  The presses come through a file named by `ALP_SCREEN_TEST_PRESS`, set
  only by the test's runtime drop-in.
- Unit tests: `alp_screen::webview` (hand-over, exit reading, safe-mode
  names, test presses), `alp_live::live` (the s hint, the systemctl calls,
  the unit's Conflicts/OOMPolicy/MemoryMax).
- Local check (dev VM, WebKitGTK 2.52, headless cage): the real alp-screen
  with a stand-in alpd; Photos x3 and Terminal x3 leave no web window
  behind; `kill -ABRT` of the gallery window leaves the main screen running
  with "Photos closed unexpectedly", the next window starts with `--safe`;
  `kill -KILL` of the web process shows our page inside the window.

## What to look at on the laptop if it happens again

Ctrl+Alt+F2, sign in, then:

    journalctl -b -u alp-screen.service --no-pager | tail -n 80
    journalctl -b _UID=$(id -u alp-kiosk) --no-pager | tail -n 80
    journalctl -k -b | grep -iE 'i915|gpu hang|oom'
    coredumpctl list 2>/dev/null | tail

`Unable to spawn` / `Failed to read pid` point at the sandbox, `Error 71`
or `i915 ... GPU HANG` at drawing, `oom-kill` at memory. With 0.2.87 the
line `alp-screen: the gallery window stopped by itself (...)` names the
signal or exit status.
