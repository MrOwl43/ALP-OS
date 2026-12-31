<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Local test VM (Windows, macOS, Linux)

Boot a test image in QEMU on your own computer and drive its screen. Based on the owner's
Windows QEMU scripts (`VM testing/`, outside git): q35, OVMF, 4 GB RAM.
These runs are for looking at screens and quick checks. CI decides whether an acceptance test
passes (emulated runs are not a pass).

## Quick start

1. Install QEMU and Python 3 (the `gh` CLI too, to download images).
   - Windows: `choco install qemu python gh`
   - macOS: `brew install qemu swtpm gh`
2. Download a test image. Test builds are CI artifacts and expire after 14 days:

   ```bash
   gh api "repos/MrOwl43/ALP-OS/actions/artifacts?per_page=100" --jq '.artifacts[] | select(.expired|not) | select(.name|test("-test$")) | "\(.created_at) \(.name) run=\(.workflow_run.id)"'
   gh run download <run> -R MrOwl43/ALP-OS -n <name> -D image
   ```

3. Run the scripted screen walk (on Windows use `python`, on macOS `python3`):

   ```bash
   python tests/vm/t-local-screen.py image/<name>.img.xz
   ```

   Expect `PASS: T-LOCAL-SCREEN`. Screenshots go to `out/qa/local-screen/`.

## Interactive VM (window, data disks, saved state)

```bash
tests/vm/run-local.py <image>            # start; state is kept between runs
tests/vm/run-local.py --reset <image>    # delete saved state and start clean
```

State lives in `<workspace>/builds/vm-local/<image-name>/` (outside git, shared by all
checkouts): `system.qcow2` (16G overlay, the image is never written), `data1.qcow2` and
`data2.qcow2` (80G each, sparse; `ALP_DATA_SIZE`), `vars.fd` (firmware settings).
Defaults: 4G RAM (the ALP-OS minimum, `ALP_RAM`), SSH on `127.0.0.1:3622` (`ALP_SSH_PORT`),
`ALP_TPM=1` for a virtual TPM. Same machine as the Windows `ALP-OS-Unet.cmd`.
Every disk gets a serial number (`ALPSYS001`, `ALPDATA001`, `ALPDATA002`): without it the guest has no
`/dev/disk/by-id` names and the installer stops at step 0 with ALP-INST-403 ("disk vdb has no by-id name").
`ALP_DISKS="1 3:72G"` starts with data disk 2 left out (as if broken) and a smaller third disk;
the files of the disks left out are kept. A checkpoint: stop the VM and copy the state folder
(`cp -Rc` on macOS costs no space), put it back to repeat a step.
Data disks default to 80G because the Welcome step refuses a computer whose largest disk is under 64 GB.
Tested: headless boot to the lock screen, `--reset`. Not tested: the window (`cocoa`) mode, TPM.

### Driving the screen from a terminal (screenshots, keys, clicks)

`ALP_HEADLESS=1 tests/vm/run-local.py <image>` runs without a window and opens a control socket
(`<state>/qmp.sock`). `tests/lib/vmctl.py` uses it (no extra tools; plain Python):

```bash
python3 tests/lib/vmctl.py click 1150 762         # pixel coordinates of the 1280x800 screen
python3 tests/lib/vmctl.py settle after.png       # wait until the screen is calm, then save it
python3 tests/lib/vmctl.py key esc | key alt-left | type "text" | hold ret 4 | drag 377 537 915 537 | scroll down 8
python3 tests/lib/vmctl.py shot now.png           # one screenshot, no waiting
```

What the 0.2.92 screen taught us (2026-12-21):
- Under software emulation a step change takes several seconds, and the guest repaints only on
  input: a plain screenshot often shows a half-finished cross-fade. Use `settle` after every
  click or key; it nudges the pointer so the guest repaints.
- A click needs the pointer to arrive first (GTK ignores a press that comes with the move);
  `click` already pauses between the two.
- The console UI answers only on the guest's own loopback (`127.0.0.1:8411`, host-checked) and
  the image has no `sshd`, so it cannot be opened from a browser on the Mac. The screens are the
  native `alp-screen`, so screenshots are the way to look at them.

## Drive erasing

`tests/vm/local-erase-disks.py` checks by hand what setup and Safe delete leave on the raw
disk images. It needs Docker and `qemu-img`, and only touches files in the VM state folder.

1. Start the VM once to get a state folder, stop it, delete its `data*.qcow2`, then run
   `tests/vm/local-erase-disks.py make <state>` (80G Windows-like, 80G old archive, 72G bystander).
2. Start with `ALP_HEADLESS=1 ALP_DISKS="1 2 3"` and
   `ALP_QEMU_ARGS="-set drive.data1.discard=unmap -set drive.data2.detect-zeroes=on"`
   (data1 acts like an SSD with TRIM, data2 like a hard disk).
3. Full installation: ALP-OS on the Windows disk, a new archive on the old-archive disk.
   Never pick the third disk. Each red button must show popup, STOP and LAST CHANCE pages.
4. Shut down from the screen, then run `scan <state>` and `keep <state>`.
5. Safe delete works only when ALP-OS runs from the stick (0.3.7): set `system.qcow2` and
   `vars.fd` aside, start again, restore the archive on data2, then Settings > Advanced >
   Destroy archive > Safe delete. Before that, `plant <state> 2 <offset>` near the end of
   the `alp-data` partition; afterwards `scan` must show no archive and no end markers.

To boot the installed disk, give the stick drive a blank image
(`-set drive.sys.file=<blank.qcow2>`) and, at the EFI shell, run `fs0:\EFI\BOOT\BOOTX64.EFI`.
The mouse wheel does not scroll Settings; drag the scroll bar.

## Windows notes

With "Windows Hypervisor Platform" turned on, QEMU uses it (WHPX, not tested yet); else it
falls back to software emulation. The control socket is `127.0.0.1:4455` (`ALP_QMP_PORT`).
No TPM on Windows. CI proves this path in software emulation: `.github/workflows/windows-vm.yml`
(screenshots are the `windows-vm-screens` artifact).

## Scripted screen test

`tests/vm/t-local-screen.py <image>` boots headless, waits for Welcome, presses Continue and
Back, and checks a few pixels of the 0.3 screens (1280x800, dark; an image of 0.2.x fails).
Update the points at the top of the file when the bottom bar or its colours change. It always
starts clean, in a folder of its own (`<ALP_VM_DIR>/t-local-screen/` when that is set), so a VM
you keep with `run-local.py` stays as it is.

## The CI runner on a Mac: `run-vm.sh`

`tests/vm/run-vm.sh <image>` also works on macOS: it uses QEMU's own firmware, software
emulation on Apple Silicon (a plain boot takes about 80-100 s), 4G RAM, and a `mkdir` lock
when `flock` is missing (after a `kill -9`, remove `/tmp/alp-os-locks/*.d`).

## What runs

- Works: `tests/vm/run-vm.sh <image>` (boot to healthy, probes, `ALP_TPM=1` needs a test).
- Does not run yet: scenarios that call `sfdisk`, `mkfs.*`, `debugfs` or `mount` on the host
  (`t-boot-01/03/05`, `t-budget-01`, `t-inst-01`, `t-live-02/04/05/06`, `t-immich-03`,
  `t-ui-02`, `t-upd-02`, `t-wifi-01`, `t-live-01/03`). macOS has none of these tools.
  Options: run them in a Linux container or VM, or keep them on CI.
- Not tested yet: the scenarios that use no host disk tools (`t-api-01`, `t-boot-04`,
  `t-core`, `t-format-01`, `t-immich-01/02`, `t-inst-02/04`, `t-net-01`, `t-pair-01`,
  `t-screen-*`, `t-term-01`, `t-ui-01`, `t-upd-01`).
- Never meaningful in a VM: Wi-Fi hardware, real USB sticks, real disks, Secure Boot keys.

## Unit tests inside a guest

`tests/vm/run-unit-in-vm.sh <vm-dir> <cargo-target-volume> [filter]` runs the alp-live, alp-core
and alp-storage tests in a Debian x86_64 guest. First run downloads and prepares the guest.
`grow_loop` did not finish within its 3000 s limit in software emulation (4 of 10 passed by then).

## Restart-loop proof (2026-12-23)

Method: clock at 2020-01-01 at power-on, cable out, in again 20 s after alpd armed the timer.

- 0.2.95, weekly Sunday 03:00 saved: clock sync, then "scheduled restart: restarting now" within
  1 s; 5 restarts in about 8.5 min, stopped by hand.
- 0.2.95 with the fix (3c4ef550) put into alpd: "scheduled restart skipped: this computer started
  only a moment ago"; no restart; timer armed for Sun 2026-12-27 03:00 UTC.
- 0.9.1 (USB-stick mode, two USB disks), same steps: the timer fired at the clock sync, alpd
  logged "scheduled restart skipped: this computer started only a moment ago", no restart, the
  computer stayed at the lock screen, timer armed for Sun 2026-12-27 03:00 UTC. Proof done.
- Separate fault (0.2.95 with the fix): after "Restart now" with the clock still at October, the
  archive did not open by itself: "planned-restart unlock not used (the ticket is out of time)".
