# ADR 0042: Wi-Fi drivers that may not be shipped are installed on the computer

- **Status:** accepted (owner approved the flow and chose b43 for BCM4331,
  2026-12-12)
- **Context:** older MacBooks (2011 to 2015) carry Broadcom Wi-Fi chips such
  as the BCM4331 (PCI 14e4:4331). The image already ships the firmware Debian
  may redistribute (`firmware-brcm80211` and others, ADR 0008), but that
  does not cover these chips.

## Facts (checked 2026-12-12)

- The in-kernel open driver `b43` supports BCM4331 since Linux 3.2
  (kernel wireless docs, b43 device table: "14e4:4331 | yes (3.2-rc3+) |
  BCM4331 | a/b/g/n | HT"). On this chip it works only in the 2.4 GHz band
  and without 802.11n (no HT, aggregation, 40 MHz channels or 5 GHz): about
  802.11g speed.
- `b43` needs Broadcom's firmware, which "distributions are not allowed to
  redistribute". Debian's `firmware-b43-installer` (contrib) downloads
  Broadcom's driver archive on the computer and cuts the firmware out with
  `b43-fwcutter` (free software).
- Broadcom's own driver `wl` (Debian `broadcom-sta-dkms`, non-free) gives
  full speed and 5 GHz, but Debian ships it as source that is built on the
  computer (DKMS): it needs a compiler and the kernel headers, and the built
  module is unsigned, so it loads only with Secure Boot off.
- **VERIFY before building:** the exact archive, its URL and SHA-256 that
  `firmware-b43-installer` in trixie fetches; that b43 picks it up from a
  firmware path outside `/lib/firmware`; the trixie kernel still enables
  `CONFIG_B43` with HT PHY support.

## Decision

1. ALP-OS never puts firmware or drivers that may not be redistributed in
   the image or on its servers. The computer downloads them itself, from
   the vendor's or Debian's address, after a cable is connected.
2. The read-only, checked system stays untouched. Downloaded firmware lives
   on the state partition (`/var/lib/alp/firmware`), and the kernel looks
   there through `firmware_class.path`. Nothing is written into `/usr`.
3. Each download is checked against a SHA-256 pinned in the image. A
   mismatch stops the install and nothing is kept.
4. Setup page one says, while there is no network, that a cable lets
   ALP-OS install Wi-Fi drivers and more. When a cable is in and a known
   chip has no driver, an Install button appears. Setup has no password
   yet, so it asks none. After setup, a Home message offers the same, and
   it asks for the ALP-OS Password.
5. Settings > Advanced > Drivers lists the hardware found with its driver
   state and lets the person remove an installed driver. "Install a custom
   driver" (password, warning page, slide) installs only from a list that
   ships in the image: the known chips and their Debian packages. A driver
   from a USB file is not offered (any file could carry harmful code).
6. After a system update ALP-OS checks the driver still fits and installs
   it again by itself when it needs to (firmware rarely does; a built `wl`
   module always does).
7. Every install and removal is written to the activity log.

## Driver for BCM4331 (owner chose b43, 2026-12-12)

For BCM4331: the open `b43` driver first (works with Secure Boot, nothing is
built on the computer, but 2.4 GHz only, at most 54 Mbit/s on the air),
or `wl` (full speed and 5 GHz, but a build on the computer after every
kernel update and Secure Boot off). Recommendation: `b43` now. A server
next to the router rarely needs more, and a cable stays the fast option.
`wl` can come later as a choice in Advanced > Drivers.

## Consequences

- Older MacBooks get Wi-Fi without breaking the rules of the licence or the
  immutable system.
- A tiny allowlist of chips and sources has to be kept up to date.
- The first Wi-Fi on such a computer always needs a cable once.
- The driver is installed once (field report 0.3.3: a laptop with two USB
  ports has no port left for a phone). It stays on the stick's state
  partition, a full install copies it to the installed disk
  (`target::carry_over`), and at every start alpd loads the driver again
  when the kernel looked for the firmware before that partition was mounted
  (`wifidriver::start_installed`). An install counts only once the radio is
  there; else it is offered again.
- Checked 2026-12-24 without the hardware: the pinned archive, the same tar
  and `b43-fwcutter` commands write `b43/ucode29_mimo.fw` and
  `ht0*initvals29.fw`, the files for the BCM4331. Not yet seen: the radio
  itself starting on a MacBook.
- Code: `alp_hw::wifidrivers` (known chips), `alp_live::wifidriver`
  (download, check, install, remove), alpd `drivers/install` and
  `drivers/remove`. The checksum in `wifidriver.rs` is empty until it is
  checked against trixie's `firmware-b43-installer`; until then the
  install refuses with "not ready".
