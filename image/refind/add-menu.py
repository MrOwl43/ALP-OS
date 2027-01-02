#!/usr/bin/env -S python3 -I
# SPDX-License-Identifier: AGPL-3.0-or-later
"""mkosi post-output script: the white boot menu with icons (ADR 0065).

Runs after image/older-macs/add-entry.py (mkosi.conf.d order). rEFInd
(the author's release 0.14.2, fetched and checked by tools/fetch-refind.sh
into refind/build/) is EFI/BOOT/refind_x64.efi. The firmware's fallback start
file EFI/BOOT/BOOTX64.EFI is crates/alp-start's alp-menu, which starts it in
the size that fits the screen (ADR 0108); systemd-boot stays in EFI/systemd/ and is
behind the "ALP-OS" entry, so the newest version, boot counting and the automatic
step back after a failed update work as before. Its own menu is skipped
(loader.conf timeout 0; a key held at start still shows it). Between the two
runs EFI/BOOT/alp-start.efi (crates/alp-start, ADR 0090): it picks
systemd-boot's entry for older Macs by itself on a computer that needs it.

Entries: ALP-OS, ALP-OS (older Macs), safe graphics and start errors only (the
kernel and initrd of the older-Macs entry, started by rEFInd with each UKI
profile's command line), Windows and macOS on the
computer's other disks (found by rEFInd), and the firmware settings tool.
10 seconds that are seen counting, any key stops them, the last choice starts
by itself.

With refind/build/SKIP (ALP_BOOT_MENU=classic) nothing is changed: the
image keeps the systemd-boot text menu.
"""
import importlib.util
import os
import re
import shlex
import sys
import tempfile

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


def check_art(art, text):
    """Every picture that the menu can ask for is there. A missing one would
    show as a black and yellow square (field report 0.3.4)."""
    need = set(re.findall(r"icons[-.\d]*\\([-\w]+\.png)", text))
    need |= {"os_win.png", "os_win8.png", "os_mac.png", "os_linux.png", "os_unknown.png",
             "func_firmware.png"}
    gone = sorted(n for n in need if not os.path.isfile(os.path.join(art, n)))
    if gone:
        fail(f"pictures missing in {art}: {', '.join(gone)}")


# The sizes of the menu and the shapes of its page, as the ends of the names of
# their files. crates/alp-start picks one of each by the screen (ADR 0108).
SIZES = {"0.83": "-0.83", "1": "", "1.5": "-1.5", "2": "-2"}
SHAPES = ("", "-32x9", "-21x9", "-16x10", "-3x2", "-4x3", "-10x16")
# The side of a large and of a small picture in each size.
SIDES = {"0.83": (120, 65), "1": (144, 78), "1.5": (216, 117), "2": (288, 156)}


def entry(title, icon, loader, options=None, quiet=False, end=""):
    lines = [f'menuentry "{title}" {{', f"    icon \\EFI\\BOOT\\icons{end}\\{icon}",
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


def conf(cmd_default, extra, size="1"):
    """{file name: text} of the menu in one size: the settings for each shape,
    and one small file for each entry with a command line. Of a file cut after 1024 bytes rEFInd shows the entries up to there and
    says nothing, and that is the picture of field report 0.3.4 (two of four
    entries; ADR 0065). rEFInd reads "include" in the settings only."""
    end, icons = SIZES[size], "icons" + SIZES[size]
    big, small = SIDES[size]
    initrd = om.INITRD.replace("/", "\\")
    kernel = om.KERNEL.replace("/", "\\")
    text = [
        "# Generated by image/refind/add-menu.py (ADR 0065).",
        "timeout 10",
        'default_selection "+"',
        "use_nvram false",
        # The pictures carry the names, so rEFInd's own label stays away. Its
        # line that counts the seconds comes all the same
        # (tools/refind-label.py), in the demo's letters.
        # No arrows either: with six entries on a 1366 or 1280 px screen
        # there is no room for them, and rEFInd 0.14.2 then draws a picture
        # that does not exist (menu.c, ClearWithBackground).
        "hideui label,hints,arrows,badges,editor",
        f"font {icons}\\font.png",
        f"banner {icons}\\background.png",
        "banner_scale fillscreen",
        f"selection_big {icons}\\selection_big.png",
        f"selection_small {icons}\\selection_small.png",
        f"icons_dir {icons}",
        f"big_icon_size {big}",
        f"small_icon_size {small}",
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
                 quiet="splash" in cmd_default.split(), end=end)
    files = {}
    files[f"mac{end}.conf"] = entry("ALP-OS (older Macs)", "os_alpmac.png", kernel,
                 f"{cmd_default} initrd={initrd}",
                 quiet="splash" in cmd_default.split(), end=end)
    files[f"safe{end}.conf"] = entry("ALP-OS (safe graphics)", "os_safe.png", kernel,
                 f"{extra['safe-graphics']} initrd={initrd}", end=end)
    files[f"errors{end}.conf"] = entry("ALP-OS (show start errors only)", "os_errors.png", kernel,
                 f"{extra['errors-only']} initrd={initrd}", end=end)
    out += "".join(f"include {n}\n" for n in files)
    for shape in SHAPES:
        files[f"refind{end}{shape}.conf"] = out.replace("background.png", f"background{shape}.png")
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
    first, start = (os.path.join(BUILD, n) for n in ("alp-menu.efi", "alp-start.efi"))
    for own in (first, start):
        if not os.path.isfile(own):
            fail(f"{own} missing: just _stage builds it (crates/alp-start)")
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
        menu = {}
        for size in SIZES:
            one = conf(om.started_from(cmd_default, esp_uuid),
                       {k: om.started_from(v, esp_uuid) for k, v in extra.items()}, size)
            check_art(os.path.join(ART, size), "".join(one.values()))
            menu.update(one)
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
        om.mtools("mcopy", "-o", "-i", esp, first, "::/EFI/BOOT/BOOTX64.EFI")
        om.mtools("mcopy", "-o", "-i", esp, efi, "::/EFI/BOOT/refind_x64.efi")
        om.mtools("mcopy", "-o", "-i", esp, start, "::/EFI/BOOT/alp-start.efi")
        for name in sorted(menu):
            om.mtools("mcopy", "-o", "-i", esp, os.path.join(tmp, name), f"::/EFI/BOOT/{name}")
        for size, end in SIZES.items():
            om.mtools("mmd", "-i", esp, f"::/EFI/BOOT/icons{end}")
            for name in sorted(os.listdir(os.path.join(ART, size))):
                om.mtools("mcopy", "-o", "-i", esp, os.path.join(ART, size, name),
                          f"::/EFI/BOOT/icons{end}/{name}")
        lic = os.path.join(BUILD, "COPYING")
        if os.path.isfile(lic):
            om.mtools("mcopy", "-o", "-i", esp, lic, "::/EFI/BOOT/refind-COPYING.txt")
    print(f"boot-menu: rEFInd menu with {2 + len(extra)} ALP-OS entries")


if __name__ == "__main__":
    main()
