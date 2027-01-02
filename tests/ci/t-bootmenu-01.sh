#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-BOOTMENU-01: the image build's boot menu step (image/refind/add-menu.py,
# ADR 0065) on a small stand-in image: all four ALP-OS entries, each with its
# own command line and files that exist, every picture in the size that the
# menu asks for, and the build stops when a picture or an entry is missing
# (field report 0.3.4: black and yellow squares in the menu). It does not
# start the menu; that needs a computer.
set -euo pipefail
cd "$(dirname "$(realpath "$0")")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export SOURCE_DATE_EPOCH=1700000000 SRCDIR="$tmp/src" MTOOLS_SKIP_CHECK=1
mkdir -p "$SRCDIR/refind/build" "$tmp/out"
cp -r image/older-macs "$SRCDIR/"
cp -r image/refind/add-menu.py image/refind/art "$SRCDIR/refind/"
echo "stand-in" >"$SRCDIR/refind/build/refind_x64.efi"
echo "start" >"$SRCDIR/refind/build/alp-start.efi"
echo "first" >"$SRCDIR/refind/build/alp-menu.efi"

# A start file with the two extra profiles (PE sections as ukify writes them).
uki() {
    python3 -I - "$@" <<'PY'
import struct, sys
to, *profiles = sys.argv[1:]
secs = [(b".linux", b"KERNEL"), (b".initrd", b"INITRD"),
        (b".cmdline", b"console=tty0 roothash=abc splash"), (b".profile", b"ID=main\n")]
for p in profiles:
    pid, cmd = p.split(":")
    secs += [(b".profile", f'ID="{pid}"\nTITLE="ALP-OS (x)"\n'.encode()), (b".cmdline", f"console=tty0 roothash=abc {cmd}".encode())]
head = bytearray(b"MZ".ljust(0x3C, b"\0") + struct.pack("<I", 0x40))
head += b"PE\0\0" + struct.pack("<HHIIIHH", 0x8664, len(secs), 0, 0, 0, 0, 0x22)
at, table, body = 1024, b"", b""
for name, data in secs:
    raw = data.ljust(512, b"\0")
    table += name.ljust(8, b"\0") + struct.pack("<IIIIIIHHI", len(data), 0, len(raw), at + len(body), 0, 0, 0, 0, 0)
    body += raw
open(to, "wb").write(bytes(head + table).ljust(1024, b"\0") + body)
PY
}
image() {
    local img="$tmp/out/a.raw" esp="$tmp/out/a.raw@@1048576"
    rm -f "$img"
    truncate -s 40M "$img"
    printf 'label: gpt\nstart=2048, size=69632, type=U\n' | sfdisk -q "$img"
    mformat -i "$esp" -T 69632 -F ::
    mmd -i "$esp" ::/EFI ::/EFI/BOOT ::/EFI/Linux ::/EFI/systemd ::/loader ::/loader/entries
    echo boot >"$tmp/b"
    mcopy -i "$esp" "$tmp/b" ::/EFI/systemd/systemd-bootx64.efi
    mcopy -i "$esp" "$tmp/b" ::/EFI/BOOT/BOOTX64.EFI
    printf 'timeout 3\neditor no\n' >"$tmp/l"
    mcopy -i "$esp" "$tmp/l" ::/loader/loader.conf
    uki "$tmp/uki" "$@"
    mcopy -i "$esp" "$tmp/uki" ::/EFI/Linux/alp.efi
}
build() {
    python3 -I image/older-macs/add-entry.py "$tmp/out" >/dev/null &&
        python3 -I "$SRCDIR/refind/add-menu.py" "$tmp/out"
}
bad() { echo "FAIL: $1" >&2; exit 1; }

image safe-graphics:nomodeset errors-only:loglevel=3
build
mkdir "$tmp/esp"
mcopy -s -n -Q -i "$tmp/out/a.raw@@1048576" ::/ "$tmp/esp"
python3 -I - "$tmp/esp" "$(sfdisk --part-uuid "$tmp/out/a.raw" 1 | tr A-F a-f)" <<'PY'
import os, re, struct, sys
root, uuid = sys.argv[1:]
assert len(uuid) == 36, uuid
def there(p):
    p = os.path.join(root, *p.strip("\\").split("\\"))
    assert os.path.isfile(p), f"{p} is not on the boot partition"
    return p
def size(p):
    d = open(p, "rb").read(24)
    assert d[:8] == b"\x89PNG\r\n\x1a\n", p
    return struct.unpack(">II", d[16:24])
def whole(name):
    conf = ""
    for line in open(there("\\EFI\\BOOT\\" + name)).read().splitlines(True):
        if line.startswith("include "):
            line = open(there("\\EFI\\BOOT\\" + line.split()[1])).read()
        conf += line
    return conf
for n in os.listdir(os.path.join(root, "EFI/BOOT")):
    assert not n.endswith(".conf") or os.path.getsize(os.path.join(root, "EFI/BOOT", n)) <= 1024, n
# The sizes and shapes of crates/alp-start; of each size the smallest screen.
own = open("crates/alp-start/src/lib.rs").read()
sizes, shapes = (re.findall(r'from:\s*(\d+),\s*end:\s*"([^"]*)"', own.split(f"pub const {n}: ")[1].split("];")[0])
                 for n in ("SIZES", "SHAPES"))
sizes, shapes = ([(int(at), end) for at, end in s] for s in (sizes, shapes))
assert [s[1] for s in sizes] == ["-2", "-1.5", "", "-0.83"] and len(shapes) == 7, (sizes, shapes)
for (_, end), narrow in zip(sizes, [s[0] for s in sizes[:3]] + [1024]):
    low = narrow * 9 // 16
    folder = "icons" + end
    conf = whole(f"refind{end}.conf")
    upper = 400
    for at, shape in shapes:
        page = f"{folder}\\background{shape}.png"
        assert whole(f"refind{end}{shape}.conf") == conf.replace(f"{folder}\\background.png", page), shape
        # Made for the screens that get it, and as sharp as they are.
        wide, high = size(there("\\EFI\\BOOT\\" + page))
        assert at <= 100 * wide / high < upper and wide >= narrow, (page, wide, high)
        upper = at
    entries = re.findall(r'menuentry "([^"]+)" \{\n    icon (\S+)\n    loader (\S+)\n(?:    options "([^"]*)"\n)?(?:    (graphics on)\n)?\}', conf)
    assert [e[0] for e in entries] == ["ALP-OS", "ALP-OS (older Macs)", "ALP-OS (safe graphics)",
                                       "ALP-OS (show start errors only)"], entries
    big = int(re.search(r"^big_icon_size (\d+)$", conf, re.M)[1])
    small = int(re.search(r"^small_icon_size (\d+)$", conf, re.M)[1])
    for title, icon, loader, options, _ in entries:
        assert size(there(icon)) == (big, big), icon
        there(loader)
        if loader.endswith("linux.efi"):
            there(options.split("initrd=")[1])
            assert options.count("roothash=abc") == 1
    # These start without systemd-boot, so the command line says which disk it was.
    esp = f"alp.esp={uuid}"
    want = {"ALP-OS": "", "ALP-OS (older Macs)": f"console=tty0 roothash=abc splash {esp} initrd",
            "ALP-OS (safe graphics)": f"console=tty0 roothash=abc nomodeset {esp} initrd",
            "ALP-OS (show start errors only)": f"console=tty0 roothash=abc loglevel=3 {esp} initrd"}
    # The first icon: the program that picks the way (ADR 0090), and both ways.
    assert entries[0][2] == r"\EFI\BOOT\alp-start.efi", entries
    there(r"\EFI\systemd\systemd-bootx64.efi")
    name = re.search(r'DIRECT_ENTRY: &str = "([^"]+)"', open("crates/alp-start/src/lib.rs").read())[1]
    mac = open(there("\\loader\\entries\\" + name)).read()
    assert f"\noptions console=tty0 roothash=abc splash {esp} initrd=" in mac, mac
    for title, _, _, options, _ in entries:
        assert options.split("=\\")[0] == want[title], (title, options)
    # The menu's white stays up to the loading screen (ADR 0075); the two
    # entries for finding faults show text.
    assert [bool(e[4]) for e in entries] == [True, True, False, False], entries
    icons = f"\\EFI\\BOOT\\{folder}\\"
    for n in ("os_win", "os_win8", "os_mac", "os_linux", "os_unknown"):
        assert size(there(f"{icons}{n}.png")) == (big, big), n
    assert size(there(icons + "func_firmware.png")) == (small, small)
    assert size(there(icons + "selection_big.png")) == (big * 9 // 8,) * 2
    assert size(there(icons + "selection_small.png")) == (small * 4 // 3,) * 2
    assert f"\nbanner {folder}\\background.png\n" in conf
    # 96 letters beside each other (rEFInd libeg/text.c).
    assert f"\nfont {folder}\\font.png\n" in conf
    letters = size(there(icons + "font.png"))
    assert letters[0] % 96 == 0, letters
    # The seconds are seen: the line stands under both rows (rEFInd
    # MainMenuStyle()) and is on the lowest screen of this width.
    assert re.search(r"^timeout 10$", conf, re.M)
    line = letters[1] + 4
    assert low // 2 + big * 9 // 16 + 16 + small * 4 // 3 + 16 + 2 * line <= low
    # Six entries side by side on the narrowest screen (rEFInd InitScroll).
    assert narrow // (big * 9 // 8 + 8) - 1 >= 6
    assert re.search(r"^showtools firmware$", conf, re.M)
    hidden = re.search(r"^hideui (\S+)$", conf, re.M)[1].split(",")
    assert {"label", "arrows", "editor"} <= set(hidden)
assert "timeout 0" in open(there(r"\loader\loader.conf")).read()
assert "timeout 3" in open(there(r"\loader\loader-installed.conf")).read()
PY
echo "  ok: four sizes, each with four entries, their files and every picture"

image safe-graphics:nomodeset
if build >/dev/null 2>&1; then bad "a start file without 'errors only' was accepted"; fi
image safe-graphics:nomodeset errors-only:loglevel=3
for size in 0.83 1 1.5 2; do
    for picture in func_firmware background-4x3; do
        rm "$SRCDIR/refind/art/$size/$picture.png"
        if build >/dev/null 2>&1; then bad "$picture missing in size $size was accepted"; fi
        cp "image/refind/art/$size/$picture.png" "$SRCDIR/refind/art/$size/"
    done
done
for own in alp-menu alp-start; do
    mv "$SRCDIR/refind/build/$own.efi" "$tmp/own"
    if build >/dev/null 2>&1; then bad "a menu without $own was accepted"; fi
    mv "$tmp/own" "$SRCDIR/refind/build/$own.efi"
done
echo "  ok: the build stops without an entry, a picture or a start program"
echo "PASS: T-BOOTMENU-01"
