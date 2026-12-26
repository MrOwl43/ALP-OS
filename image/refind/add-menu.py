#!/usr/bin/env -S python3 -I
# SPDX-License-Identifier: AGPL-3.0-or-later
"""mkosi post-output script: the white boot menu with icons (ADR 0065).

Runs after image/older-macs/add-entry.py (mkosi.conf.d order). rEFInd
(the author's release 0.14.2, fetched and checked by tools/fetch-refind.sh
into refind/build/) becomes the firmware's fallback
start file EFI/BOOT/BOOTX64.EFI; systemd-boot stays in EFI/systemd/ and is
behind the "ALP-OS" entry, so the newest version, boot counting and the automatic
step back after a failed update work as before. Its own menu is skipped
(loader.conf timeout 0; a key held at start still shows it). Between the two
runs EFI/BOOT/alp-start.efi (crates/alp-start, ADR 0090): it picks
systemd-boot's entry for older Macs by itself on a computer that needs it.

Entries: ALP-OS, ALP-OS (older Macs), safe graphics and start errors only (the
kernel and initrd of the older-Macs entry, started by rEFInd with each UKI
profile's command line), Windows and macOS on the
computer's other disks (found by rEFInd), and the firmware settings tool.
10 seconds, any key stops the count, the last choice starts by itself.

With refind/build/SKIP (ALP_BOOT_MENU=classic) nothing is changed: the
image keeps the systemd-boot text menu.
"""
import importlib.util
import os
import re
import shlex
import struct
import sys
import tempfile
import zlib

# mkosi runs post-output scripts from a copy; the image source folder is
# mounted at $SRCDIR (mkosi(1), Scripts).
SRC = os.environ.get("SRCDIR") or os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
HERE = os.path.join(SRC, "refind")
BUILD = os.path.join(HERE, "build")
ART = os.path.join(HERE, "art")

spec = importlib.util.spec_from_file_location(
    "older_macs", os.path.join(SRC, "older-macs", "add-entry.py"))
om = importlib.util.module_from_spec(spec)
spec.loader.exec_module(om)


def fail(msg):
    sys.exit(f"boot-menu: {msg}")


def profiles(uki_bytes):
    """{profile id: command line} for every profile of the UKI after the
    default one (UKI specification: a .profile section starts each)."""
    secs = om.sections(uki_bytes)
    base = om.default_profile(secs)
    base_cmd = om.mangle_cmdline(base[".cmdline"])
    out = {}
    names = [n for n, _ in secs]
    starts = [i for i, n in enumerate(names) if n == ".profile"]
    for k, i in enumerate(starts):
        if k == 0:
            continue  # the first .profile block is the default profile's
        end = starts[k + 1] if k + 1 < len(starts) else len(secs)
        meta = secs[i][1].decode("utf-8", "replace")
        # mkosi writes ID="errors-only", as in os-release. Taken with its
        # quotes, 0.3.4 had no safe graphics and no show errors entry.
        pid = next((" ".join(shlex.split(l[3:])) for l in meta.splitlines() if l.startswith("ID=")), "")
        own = dict(secs[i + 1:end])
        cmd = om.mangle_cmdline(own[".cmdline"]) if ".cmdline" in own else base_cmd
        if "roothash=" not in cmd:
            cmd = f"{base_cmd} {cmd}"
        if pid:
            out[pid] = cmd
    return out


def png_read(path):
    """(width, height, rows of RGB bytes) of an 8-bit RGB PNG."""
    with open(path, "rb") as f:
        data = f.read()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        fail(f"{path} is not a PNG file")
    at, packed, w, h = 8, b"", 0, 0
    while at < len(data):
        n, kind = struct.unpack(">I4s", data[at:at + 8])
        body = data[at + 8:at + 8 + n]
        at += 12 + n
        if kind == b"IHDR":
            w, h, *form = struct.unpack(">IIBBBBB", body)
            if form != [8, 2, 0, 0, 0]:
                fail(f"{path} is not a plain RGB picture")
        elif kind == b"IDAT":
            packed += body
    raw, line = zlib.decompress(packed), 3 * w
    rows, last = [], bytearray(line)
    for y in range(h):
        kind = raw[y * (line + 1)]
        row = bytearray(raw[y * (line + 1) + 1:(y + 1) * (line + 1)])
        for i in range(line):
            a = row[i - 3] if i >= 3 else 0
            b, c = last[i], last[i - 3] if i >= 3 else 0
            if kind == 1:
                add = a
            elif kind == 2:
                add = b
            elif kind == 3:
                add = (a + b) // 2
            elif kind == 4:
                pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - 2 * c)
                add = a if pa <= pb and pa <= pc else b if pb <= pc else c
            else:
                add = 0
            row[i] = (row[i] + add) & 255
        rows.append(row)
        last = row
    return w, h, rows


def png_write(path, w, h, rows):
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
    raw = b"".join(b"\0" + bytes(r) for r in rows)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def with_version(version, to):
    """The background with "alpha <version>" at the top right. chip.png holds
    the parts: 58 px left end, 0-9 (9 px each), the dot (5 px), 12 px right
    end."""
    w, h, rows = png_read(os.path.join(ART, "background.png"))
    _, ch, chip = png_read(os.path.join(ART, "chip.png"))
    parts = [(0, 58)]
    parts += [(148, 5) if c == "." else (58 + 9 * int(c), 9) for c in version]
    parts += [(153, 12)]
    x, top = w - 22 - sum(n for _, n in parts), 18
    for at, n in parts:
        for y in range(ch):
            rows[top + y][3 * x:3 * (x + n)] = chip[y][3 * at:3 * (at + n)]
        x += n
    png_write(to, w, h, rows)


def check_art(text):
    """Every picture that the menu can ask for is there. A missing one would
    show as a black and yellow square (field report 0.3.4)."""
    need = set(re.findall(r"icons\\(\w+\.png)", text))
    need |= {"os_win.png", "os_win8.png", "os_mac.png", "os_linux.png", "os_unknown.png",
             "func_firmware.png", "chip.png"}
    gone = sorted(n for n in need if not os.path.isfile(os.path.join(ART, n)))
    if gone:
        fail(f"pictures missing in refind/art: {', '.join(gone)}")


def entry(title, icon, loader, options=None, quiet=False):
    lines = [f'menuentry "{title}" {{', f"    icon \\EFI\\BOOT\\icons\\{icon}",
             f"    loader {loader}"]
    if options is not None:
        if '"' in options:
            fail("a command line holds a quote")
        lines.append(f'    options "{options}"')
    if quiet:
        # The menu's white stays until the loading screen (ADR 0075);
        # otherwise rEFInd shows a black page with text.
        lines.append("    graphics on")
    lines.append("}")
    return "\n".join(lines) + "\n"


def conf(cmd_default, extra):
    """{file name: text}. One small file for each entry with a command line:
    of a file cut after 1024 bytes rEFInd shows the entries up to there and
    says nothing, and that is the picture of field report 0.3.4 (two of four
    entries; ADR 0065). rEFInd reads "include" in refind.conf only."""
    initrd = om.INITRD.replace("/", "\\")
    kernel = om.KERNEL.replace("/", "\\")
    text = [
        "# Generated by image/refind/add-menu.py (ADR 0065).",
        "timeout 10",
        'default_selection "+"',
        "use_nvram false",
        # The pictures carry the names; rEFInd's own label and its
        # count-down line under the icons stay away.
        # No arrows either: with six entries on a 1366 or 1280 px screen
        # there is no room for them, and rEFInd 0.14.2 then draws a picture
        # that does not exist (menu.c, ClearWithBackground).
        "hideui label,hints,arrows,badges,editor",
        "banner icons\\background.png",
        "banner_scale fillscreen",
        "selection_big icons\\selection_big.png",
        "selection_small icons\\selection_small.png",
        "icons_dir icons",
        "big_icon_size 152",
        "small_icon_size 144",
        "showtools firmware",
        "scanfor manual,internal,external",
        # Our own start files are the manual entries; Windows and macOS
        # are found on the other disks.
        "dont_scan_dirs EFI/Linux,EFI/systemd,EFI/alp-os-mac,EFI/BOOT,EFI/tools",
        'dont_scan_volumes "Recovery HD","Recovery","Preboot","VM","Update"',
        "scan_all_linux_kernels false",
        "",
    ]
    out = "\n".join(text) + "\n"
    out += entry("ALP-OS", "os_alp.png", "\\EFI\\BOOT\\alp-start.efi",
                 quiet="splash" in cmd_default.split())
    files = {}
    files["mac.conf"] = entry("ALP-OS (older Macs)", "os_alpmac.png", kernel,
                 f"{cmd_default} initrd={initrd}",
                 quiet="splash" in cmd_default.split())
    files["safe.conf"] = entry("ALP-OS (safe graphics)", "os_safe.png", kernel,
                 f"{extra['safe-graphics']} initrd={initrd}")
    files["errors.conf"] = entry("ALP-OS (show start errors only)", "os_errors.png", kernel,
                 f"{extra['errors-only']} initrd={initrd}")
    files["refind.conf"] = out + "".join(f"include {n}\n" for n in files)
    for name, text in files.items():
        if len(text.encode()) > 1024:
            fail(f"{name} is longer than 1024 bytes")
    return files


def main():
    if os.path.exists(os.path.join(BUILD, "SKIP")):
        print("boot-menu: classic menu (refind/build/SKIP), nothing changed")
        return
    efi = os.path.join(BUILD, "refind_x64.efi")
    if not os.path.isfile(efi):
        fail(f"{efi} missing: run tools/fetch-refind.sh (or ALP_BOOT_MENU=classic)")
    outdir = sys.argv[1] if len(sys.argv) > 1 else os.environ.get("OUTPUTDIR", "/work/out")
    start = os.path.join(BUILD, "alp-start.efi")
    if not os.path.isfile(start):
        fail(f"{start} missing: just _stage builds it (crates/alp-start)")
    raws = sorted(
        os.path.join(outdir, n) for n in os.listdir(outdir)
        if n.endswith(".raw") and os.path.isfile(os.path.join(outdir, n))
        and not os.path.islink(os.path.join(outdir, n))
    )
    if len(raws) != 1:
        fail(f"expected one disk image in {outdir}, found {len(raws)}")
    offset, esp_uuid = om.esp_part(raws[0])
    esp = f"{raws[0]}@@{offset}"
    have = om.mtools("mdir", "-b", "-i", esp, "::/EFI/systemd", capture=True).lower()
    if "systemd-bootx64.efi" not in have:
        fail("systemd-boot is not in EFI/systemd")
    if os.path.basename(om.ENTRY) not in om.mtools("mdir", "-b", "-i", esp, "::/loader/entries", capture=True):
        fail(f"{om.ENTRY} is not on the boot partition")
    ukis = [l.strip() for l in om.mtools("mdir", "-b", "-i", esp, "::/EFI/Linux", capture=True).splitlines()
            if l.strip().lower().endswith(".efi")]
    if len(ukis) != 1:
        fail(f"expected one start file in EFI/Linux, found {len(ukis)}")
    with tempfile.TemporaryDirectory(dir="/var/tmp" if os.path.isdir("/var/tmp") else None) as tmp:
        uki = os.path.join(tmp, "uki.efi")
        om.mtools("mcopy", "-n", "-i", esp, ukis[0], uki)
        with open(uki, "rb") as f:
            data = f.read()
        _, _, cmd_default = om.parts(data)
        extra = profiles(data)
        missing = {"safe-graphics", "errors-only"} - set(extra)
        if missing:
            for name, body in om.sections(data):
                print(f"boot-menu: {name} {len(body)} {body[:60]!r}" if name in (".profile", ".cmdline")
                      else f"boot-menu: {name} {len(body)}")
            fail(f"the start file ({len(data)} bytes) has no {', '.join(sorted(missing))} entry")
        menu = conf(om.started_from(cmd_default, esp_uuid),
                    {k: om.started_from(v, esp_uuid) for k, v in extra.items()})
        check_art("".join(menu.values()))
        for name, text in menu.items():
            with open(os.path.join(tmp, name), "w") as f:
                f.write(text)
        loader = os.path.join(tmp, "loader.conf")
        om.mtools("mcopy", "-n", "-i", esp, "::/loader/loader.conf", loader)
        with open(loader) as f:
            text = f.read()
        if "\ntimeout 3\n" not in "\n" + text:
            fail("loader.conf has no 'timeout 3' line")
        text = ("\n" + text).replace("\ntimeout 3\n", "\n# rEFInd's menu comes first (ADR 0065).\ntimeout 0\n")[1:]
        with open(loader, "w") as f:
            f.write(text)
        # The original stays for installed systems, which get no icon menu
        # yet (alp-installer copies loader-installed.conf when present).
        om.mtools("mcopy", "-n", "-i", esp, "::/loader/loader.conf",
                  os.path.join(tmp, "loader-installed.conf"))
        om.mtools("mcopy", "-o", "-i", esp, os.path.join(tmp, "loader-installed.conf"),
                  "::/loader/loader-installed.conf")
        om.mtools("mcopy", "-o", "-i", esp, loader, "::/loader/loader.conf")
        om.mtools("mmd", "-i", esp, "::/EFI/BOOT/icons")
        om.mtools("mcopy", "-o", "-i", esp, efi, "::/EFI/BOOT/BOOTX64.EFI")
        om.mtools("mcopy", "-o", "-i", esp, start, "::/EFI/BOOT/alp-start.efi")
        for name in sorted(menu):
            om.mtools("mcopy", "-o", "-i", esp, os.path.join(tmp, name), f"::/EFI/BOOT/{name}")
        with open(os.path.join(SRC, "extra/usr/lib/alp/release")) as f:
            version = f.read().split()[-1]
        if not re.fullmatch(r"[0-9]+(\.[0-9]+)+", version):
            fail(f"'{version}' is not a version")
        background = os.path.join(tmp, "background.png")
        with_version(version, background)
        om.mtools("mcopy", "-o", "-i", esp, background, "::/EFI/BOOT/icons/background.png")
        for name in sorted(os.listdir(ART)):
            if name.endswith(".png") and name not in ("background.png", "chip.png"):
                om.mtools("mcopy", "-o", "-i", esp, os.path.join(ART, name), f"::/EFI/BOOT/icons/{name}")
        lic = os.path.join(BUILD, "COPYING")
        if os.path.isfile(lic):
            om.mtools("mcopy", "-o", "-i", esp, lic, "::/EFI/BOOT/refind-COPYING.txt")
    print(f"boot-menu: rEFInd menu with {2 + len(extra)} ALP-OS entries")


if __name__ == "__main__":
    main()
