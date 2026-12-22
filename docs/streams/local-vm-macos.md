<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Local VM tests (macOS on Apple Silicon, Windows, Linux)

Owner's request, 2026-12-16. Based on the Windows QEMU scripts in `VM testing/`
(`ALP-OS.cmd`, `ALP-OS-Unet.cmd`), which show the same machine: q35, OVMF, 4 GB RAM.

## Setup

```bash
brew install qemu swtpm
```

`tests/vm/run-vm.sh` detects macOS and then:
- uses the firmware shipped with QEMU (`edk2-x86_64-code.fd`, `edk2-i386-vars.fd`);
- turns on software emulation (TCG) by itself: an x86 guest cannot use HVF on Apple Silicon;
- skips the "wait for a calm host" step and reads QEMU memory with `ps`.
`tests/lib/locks.sh` falls back to a `mkdir` lock when `flock` is missing
(after a `kill -9`, remove `/tmp/alp-os-locks/*.d`).

## Measured (2026-12-16)

Plain boot of the 0.2.92 test image: reaches `alp-healthy.target` in 77 s, 2 GiB guest,
about 830 MiB host memory (before the default became 4G).
Passed: `t-boot-04`, `t-net-01`. Failed on this image at 2G and 4G: `t-inst-02`, `t-inst-04`,
`t-pair-01`, `t-term-01` (the live API on port 8411 refuses connections; cause not confirmed).

## Interactive VM (window, data disks, saved state)

```bash
tests/vm/run-local.py <image>            # start; state is kept between runs
tests/vm/run-local.py --reset <image>    # delete saved state and start clean
```

State lives in `<workspace>/builds/vm-local/<image-name>/` (outside git, shared by all
checkouts): `system.qcow2` (16G overlay, the image is never written), `data1.qcow2` and
`data2.qcow2` (32G each, sparse; `ALP_DATA_SIZE`), `vars.fd` (firmware settings).
Defaults: 4G RAM (the ALP-OS minimum, `ALP_RAM`), SSH on `127.0.0.1:3622` (`ALP_SSH_PORT`),
`ALP_TPM=1` for a virtual TPM. Same machine as the Windows `ALP-OS-Unet.cmd`.
Every disk gets a serial number (`ALPSYS001`, `ALPDATA001`, `ALPDATA002`): without it the guest has no
`/dev/disk/by-id` names and the installer stops at step 0 with ALP-INST-403 ("disk vdb has no by-id name").
Data disks default to 80G because the Welcome step refuses a computer whose largest disk is under 64 GB.
Tested: headless boot to the lock screen, `--reset`. Not tested: the window (`cocoa`) mode, TPM.

### Driving the screen from a terminal (screenshots, keys, clicks)

`ALP_HEADLESS=1 tests/vm/run-local.py <image>` runs without a window and opens a control socket
(`<state>/qmp.sock`). `tests/lib/vmctl.py` uses it (no extra tools; plain Python):

```bash
python3 tests/lib/vmctl.py click 845 618          # pixel coordinates of the 1280x800 screen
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
`run-vm.sh` now defaults to 4G RAM as well.

## Windows

Install QEMU (https://qemu.weilnetz.de/w64/ or `choco install qemu`) and Python 3, then:

```bat
python tests\vm\run-local.py C:\path\ALP-OS-alpha-X-test.img.xz
python tests\lib\vmctl.py shot now.png
python tests\vm\t-local-screen.py C:\path\ALP-OS-alpha-X-test.img.xz
```

The `.img.xz` is unpacked by the launcher. With "Windows Hypervisor Platform" turned on, QEMU
uses it (WHPX); else it falls back to software emulation. The control socket is
`127.0.0.1:4455` (`ALP_QMP_PORT`). No TPM on Windows. CI proves this path:
`.github/workflows/windows-vm.yml` (screenshots are kept as the `windows-vm-screens` artifact).

## Scripted screen test

`tests/vm/t-local-screen.py <image>` boots headless, waits for Welcome, presses Continue and
Back, and checks a few pixels (1280x800 layout: update the points when the card moves).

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
