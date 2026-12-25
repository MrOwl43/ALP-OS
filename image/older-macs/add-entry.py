#!/usr/bin/env -S python3 -I
# SPDX-License-Identifier: AGPL-3.0-or-later
"""mkosi post-output script: the "ALP-OS (older Macs)" boot menu entry.

Field bug (docs/research/macbook-uki-initrd-corrupt.md, ADR 0030): on a
MacBookPro8,1 the start file (UKI) stops with "Initramfs unpacking failed:
ZSTD-compressed data is corrupt". The UKI hands its initrd to the kernel
through systemd-stub's LoadFile2 protocol, and the kernel's EFI stub then
places it anywhere in memory (above 4 GB on that machine). The kernel's own
`initrd=` file loading tries below 2 GB first.

This script runs after mkosi has written the disk image (the only stage that
sees the finished UKI, whose command line carries the dm-verity root hash).
It reads the one UKI on the image's ESP and writes, on the same ESP:

  /EFI/alp-os-mac/linux.efi    the UKI's .linux section (the kernel's EFI stub)
  /EFI/alp-os-mac/initrd       the UKI's .ucode (if any, padded to 4 bytes)
                               and .initrd sections, as systemd-stub joins them
  /loader/entries/alp-os-older-macs.conf
                               a Type #1 entry with the `efi` key: systemd-boot
                               starts the kernel as a plain EFI program and
                               registers no LoadFile2 initrd for it (systemd
                               v257 src/boot/boot.c, initrd_prepare() and
                               initrd_register()); `options` is the default
                               profile's command line plus `alp.esp=` (the partition
                               UUID of this ESP) and `initrd=`.

The entry has no sort-key, so systemd-boot lists it after the UKI entries
(which get IMAGE_ID as sort key) and never picks it as the default.
File times come from SOURCE_DATE_EPOCH (mtools honours it), so two builds
stay identical. tests/vm/check-uki.py `older-macs` checks the result.
"""
import os
import struct
import subprocess
import sys
import tempfile
import uuid

ESP_TYPE = uuid.UUID("c12a7328-f81f-11d2-ba4b-00a0c93ec93b")
DIR = "/EFI/alp-os-mac"
KERNEL = f"{DIR}/linux.efi"
INITRD = f"{DIR}/initrd"
ENTRY = "/loader/entries/alp-os-older-macs.conf"
TITLE = "ALP-OS (older Macs)"


def fail(msg):
    sys.exit(f"older-macs: {msg}")


def esp_part(image):
    """(byte offset, partition UUID) of the image's one ESP (GPT, 512 or 4096
    byte sectors)."""
    with open(image, "rb") as f:
        for ss in (512, 4096):
            f.seek(ss)
            hdr = f.read(92)
            if hdr[:8] != b"EFI PART":
                continue
            lba, count, size = struct.unpack_from("<QII", hdr, 72)
            f.seek(lba * ss)
            table = f.read(count * size)
            found = []
            for i in range(count):
                e = table[i * size:(i + 1) * size]
                if uuid.UUID(bytes_le=e[:16]) == ESP_TYPE:
                    found.append((struct.unpack_from("<Q", e, 32)[0] * ss,
                                  str(uuid.UUID(bytes_le=e[16:32]))))
            if len(found) != 1:
                fail(f"expected one ESP in {image}, found {len(found)}")
            return found[0]
    fail(f"{image} has no GPT")


def started_from(cmdline, esp_uuid):
    """The command line with the disk it starts from: a start that does not
    go through systemd-boot (rEFInd's kernel entries) sets no
    LoaderDevicePartUUID, and alp_hw::inspect then reads this word."""
    if any(w.startswith("alp.esp=") for w in cmdline.split()):
        fail("the start file's command line already has alp.esp=")
    return f"{cmdline} alp.esp={esp_uuid}"


def sections(data):
    """PE sections in file order: [(name, bytes)], each the exact size
    (VirtualSize; ukify pads the file data, not the virtual size)."""
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe:pe + 4] != b"PE\0\0":
        fail("the start file is not a PE file")
    count = struct.unpack_from("<H", data, pe + 6)[0]
    opt_size = struct.unpack_from("<H", data, pe + 20)[0]
    table = pe + 24 + opt_size
    out = []
    for i in range(count):
        off = table + 40 * i
        name = data[off:off + 8].rstrip(b"\0").decode("ascii", "replace")
        vsize, _, rsize, rptr = struct.unpack_from("<IIII", data, off + 8)
        if name in (".linux", ".initrd", ".ucode", ".cmdline") and vsize > rsize:
            fail(f"section {name} is larger in memory than in the file")
        out.append((name, data[rptr:rptr + (min(vsize, rsize) if vsize else rsize)]))
    return out


def default_profile(secs):
    """The sections systemd-stub uses for profile 0: those before the first
    .profile, replaced by any of the same name between the first and the
    second .profile (UKI specification, multi-profile UKIs)."""
    names = [n for n, _ in secs]
    if ".profile" not in names:
        return dict(secs)
    first = names.index(".profile")
    eff = dict(secs[:first])
    for name, body in secs[first + 1:]:
        if name == ".profile":
            break
        eff[name] = body
    return eff


def mangle_cmdline(raw):
    """systemd-stub's mangle_stub_cmdline(): text up to the first NUL,
    leading whitespace dropped, control characters turned into spaces,
    trailing whitespace dropped."""
    text = raw.split(b"\0", 1)[0].decode("utf-8")
    text = "".join(" " if ord(c) <= 0x20 or ord(c) == 0x7F else c for c in text)
    return text.strip(" ")


def pad4(b):
    return b + b"\0" * (-len(b) % 4)


def parts(uki_bytes):
    """(kernel, initrd, cmdline) of the UKI's default profile."""
    eff = default_profile(sections(uki_bytes))
    for need in (".linux", ".initrd", ".cmdline"):
        if need not in eff:
            fail(f"the start file has no {need} section")
    initrd = (pad4(eff[".ucode"]) if ".ucode" in eff else b"") + eff[".initrd"]
    cmdline = mangle_cmdline(eff[".cmdline"])
    if any(w.startswith("initrd=") for w in cmdline.split()):
        fail("the start file's command line already has initrd=")
    return eff[".linux"], initrd, cmdline


def entry_text(cmdline):
    initrd_path = INITRD.replace("/", "\\")
    return (
        "# Generated by image/older-macs/add-entry.py (ADR 0030): the default\n"
        "# start file's kernel, initrd and command line, loaded by the kernel's\n"
        "# own initrd= path instead of systemd-stub (older Mac firmware).\n"
        f"title {TITLE}\n"
        f"efi {KERNEL}\n"
        f"options {cmdline} initrd={initrd_path}\n"
    )


def mtools(*args, capture=False):
    env = dict(os.environ, MTOOLS_SKIP_CHECK="1")
    r = subprocess.run(list(args), env=env, check=False,
                       stdout=subprocess.PIPE if capture else None)
    if r.returncode != 0:
        fail(f"{args[0]} failed ({r.returncode})")
    return r.stdout.decode() if capture else None


def main():
    if not os.environ.get("SOURCE_DATE_EPOCH"):
        fail("SOURCE_DATE_EPOCH is not set (file times would differ between builds)")
    outdir = sys.argv[1] if len(sys.argv) > 1 else os.environ.get("OUTPUTDIR", "/work/out")
    raws = sorted(
        os.path.join(outdir, n) for n in os.listdir(outdir)
        if n.endswith(".raw") and os.path.isfile(os.path.join(outdir, n))
        and not os.path.islink(os.path.join(outdir, n))
    )
    if len(raws) != 1:
        fail(f"expected one disk image in {outdir}, found {len(raws)}")
    image = raws[0]
    offset, esp_uuid = esp_part(image)
    esp = f"{image}@@{offset}"
    ukis = [l.strip() for l in mtools("mdir", "-b", "-i", esp, "::/EFI/Linux", capture=True).splitlines()
            if l.strip().lower().endswith(".efi")]
    if len(ukis) != 1:
        fail(f"expected one start file in the ESP's EFI/Linux, found {len(ukis)}")
    # /var/tmp: on disk in mkosi's sandbox (its /tmp is in memory).
    with tempfile.TemporaryDirectory(dir="/var/tmp" if os.path.isdir("/var/tmp") else None) as tmp:
        uki = os.path.join(tmp, "uki.efi")
        mtools("mcopy", "-n", "-i", esp, ukis[0], uki)
        with open(uki, "rb") as f:
            kernel, initrd, cmdline = parts(f.read())
        files = {
            "linux.efi": kernel,
            "initrd": initrd,
            "entry.conf": entry_text(started_from(cmdline, esp_uuid)).encode(),
        }
        for name, body in files.items():
            with open(os.path.join(tmp, name), "wb") as f:
                f.write(body)
        # /loader/entries may not exist yet (UKIs need none).
        have = mtools("mdir", "-b", "-i", esp, "::/loader", capture=True).lower()
        dirs = [f"::{DIR}"]
        if "/loader/entries" not in have:
            dirs.insert(0, "::/loader/entries")
        mtools("mmd", "-i", esp, *dirs)
        mtools("mcopy", "-i", esp, os.path.join(tmp, "linux.efi"), f"::{KERNEL}")
        mtools("mcopy", "-i", esp, os.path.join(tmp, "initrd"), f"::{INITRD}")
        mtools("mcopy", "-i", esp, os.path.join(tmp, "entry.conf"), f"::{ENTRY}")
    print(f"older-macs: added {ENTRY} ({len(kernel)} byte kernel, {len(initrd)} byte initrd)")


if __name__ == "__main__":
    main()
