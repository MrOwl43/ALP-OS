<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Research: "ZSTD-compressed data is corrupt" on a 2011 MacBook Pro

*Field bug, 2026-11-30. Decision taken from it: ADR 0030 (a test-build
boot menu entry, "ALP-OS (older Macs)"). Facts carry source links;
"Hypothesis" and "Uncertain" are judgement.*

## Symptom

- Machine: MacBookPro8,1 (2011, Sandy Bridge, Apple EFI, about 8 GB RAM).
- Image: ALP-OS, Debian 13 trixie, kernel 6.12.111+deb13-amd64,
  systemd-boot 257, unsigned UKI built by mkosi/ukify (56.7 MB; base
  initrd 30.6 MB zstd plus a modules initrd).
- Every boot menu entry (default, "safe graphics", "show start errors
  only") stops at about 0.39 s with
  `Initramfs unpacking failed: ZSTD-compressed data is corrupt`, then
  `No working init found`.
- The same stick starts on an ASUS laptop and in QEMU (T-BOOT-04 also
  starts it on QEMU's SandyBridge processor model from a USB stick).
- Other Linux systems started through GRUB or Ventoy work on these Macs
  (EndeavourOS "Cassini" reports from Mac users).

## Evidence (sources)

1. **How a UKI passes its initrd.** systemd-stub (in the UKI) joins the
   `.ucode` and `.initrd` sections and registers them with the LoadFile2
   protocol on the `LINUX_EFI_INITRD_MEDIA_GUID` device path
   (systemd v257 `src/boot/stub.c`, `combine_initrds()`, and
   `src/boot/initrd.c`, `initrd_register()`;
   https://github.com/systemd/systemd/tree/v257/src/boot).
2. **Where the kernel puts it.** Linux v6.12
   `drivers/firmware/efi/libstub/x86-stub.c` calls
   `efi_load_initrd(image, hdr->initrd_addr_max, ULONG_MAX, &initrd)`;
   `hdr->initrd_addr_max` is `INT_MAX` (just under 2 GB) for the PE entry
   point. In `efi-stub-helper.c`, `efi_load_initrd()` first tries
   `efi_load_initrd_dev_path(&initrd, hard_limit)`, which allocates the
   buffer with only the hard limit (`ULONG_MAX`): the firmware may put it
   anywhere, on an 8 GB machine typically above 4 GB (EDK2-style
   firmware allocates from the top down). Only when no LoadFile2 initrd
   exists does it fall back to `efi_load_initrd_cmdline()` (the `initrd=`
   option), and `handle_cmdline_files()` in `file.c` tries the soft limit
   (2 GB) first and the hard limit only if that fails.
   Sources: https://github.com/torvalds/linux/blob/v6.12/drivers/firmware/efi/libstub/x86-stub.c ,
   https://github.com/torvalds/linux/blob/v6.12/drivers/firmware/efi/libstub/efi-stub-helper.c ,
   https://github.com/torvalds/linux/blob/v6.12/drivers/firmware/efi/libstub/file.c
3. **Upstream knows firmware has trouble above the soft limit.** The patch
   "x86/efistub: Reinstate soft limit for initrd loading"
   (https://lore.kernel.org/all/20240328150517.2584470-2-ardb+git@google.com/T/)
   put the 2 GB preference back for the `initrd=` path after reports of
   broken firmware. The LoadFile2 path in v6.12 still uses the hard limit.
4. **No command line option changes it.** The LoadFile2 allocation takes
   no limit from the command line; `efi=nochunk`, `efi=noinitrd` and
   similar options do not move it (checked in the same files).
5. **systemd-boot does not register a LoadFile2 initrd for an `efi`
   entry.** In systemd v257 `src/boot/boot.c`, `initrd_prepare()` returns
   no initrd unless the entry type is `LOADER_LINUX` (the `linux` key) and
   it has `initrd` lines; `initrd_register()` (`initrd.c`) does nothing for
   a zero size. An entry with the `efi` key gets its `options` as the
   program's LoadOptions, so the kernel's EFI stub reads `initrd=` from
   there and loads the file from the same volume (the ESP).
   Note: a Type #1 entry with the `linux` key would NOT help: systemd-boot
   then loads the initrd itself and registers it with LoadFile2 too.

## Hypothesis

Apple's EFI on this 2011 machine (or the memory it hands out above 4 GB
while boot services run) corrupts the initrd buffer that the kernel stub
allocated for the LoadFile2 initrd. GRUB's x86 Linux loaders have
historically placed the initrd in low memory themselves, which would
explain why GRUB and Ventoy systems start (**VERIFY**: newer GRUB
versions can also use LoadFile2; which GRUB the working reports used is
not known). If the
kernel loads the same initrd bytes through its own `initrd=` path (below
2 GB), the Mac should start.

## Uncertain

- This is not confirmed on the machine. The "older Macs" entry
  (ADR 0030) is the test: same kernel, same initrd bytes, same command
  line; only the way the initrd reaches memory differs. If it starts,
  the hypothesis holds; if it fails the same way, memory placement is not
  the cause and the next suspects are: the firmware's USB reads of large
  files (GRUB reads through the same firmware, so less likely),
  systemd-stub's own copy (it also allocates pages), or the kernel's
  decompression area.
- That the buffer really lands above 4 GB on this Mac is inferred from
  the allocation call, not measured. The T-BOOT-05 VM test shows where
  QEMU/OVMF puts it (`RAMDISK:` line on the console), not where Apple's
  firmware does. A console photo of `RAMDISK: [mem ...]` from the Mac
  (visible with the new entry, which does not hide early messages) would
  settle where the working path put it.
- systemd sources were read at the v257 tag; trixie ships 257.x stable
  updates (a 257.13 was current on 2026-10-16, docs/research/disk-layout.md).
  The functions above are not expected to differ in stable updates
  (**VERIFY** against the exact trixie source package if this becomes
  permanent).
- mkosi 26 puts microcode in a separate `.ucode` section when ukify and
  the stub are 256 or newer (mkosi v26 `build_uki()`); the image currently
  installs no microcode package, so there is none. The entry's initrd
  file still copies `.ucode` first, padded to 4 bytes, the way
  systemd-stub joins them, in case one is added later.

## What the new entry loses compared with the UKI

Only systemd-stub's extras, none of which ALP-OS uses today: PCR 11/12
measurements (the index's TPM key is bound to PCR 7 only,
`crates/alp-live/src/index.rs` `TPM_PCRS`), `/.extra/os-release` and
`/.extra/profile` in the initrd, credentials and system extensions from
the ESP, and the `StubInfo`/`StubFeatures` EFI variables. With Secure
Boot on (later, signed builds) the kernel would be signed but its initrd
file would not be covered by a signature: the entry is not suitable for a
signed release as it is (ADR 0030).
