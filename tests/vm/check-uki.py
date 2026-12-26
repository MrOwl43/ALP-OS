#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Checks inside a built start file (UKI), without booting it.

  check-uki.py profile <uki> <profile-id> <cmdline-word>
      The UKI has a profile with this ID whose own .cmdline section holds
      the word (the kernel itself also contains words like "nomodeset", so
      a plain search of the file proves nothing).
  check-uki.py modules <uki> <module> [<module> ...]
      The initrd carries each kernel module (basename, '-' and '_' alike) or
      file (its whole path without the first '/').
      The initrd is mkosi's concatenation of cpio archives, some zstd
      compressed (base initrd and modules initrd zstd; microcode and this
      image's own raw), with zero padding between them.
  check-uki.py older-macs <uki> <entry.conf> <kernel> <initrd>
      The "ALP-OS (older Macs)" boot menu entry (ADR 0030,
      image/older-macs/add-entry.py) starts the same kernel, initrd and
      command line as the UKI's default profile, byte for byte, through the
      kernel's own initrd= path: an `efi` entry (systemd-boot then registers
      no LoadFile2 initrd), options = the UKI's command line plus one
      initrd= word, no `linux`/`initrd`/`sort-key` key (it must stay after
      the UKI entries, never the default).

Exit 0 when every check passes, 1 otherwise; prints one line per check.
Field bug 0.2.7 (old laptops, blinking cursor): image/mkosi.conf
KernelInitrdModules= and image/mkosi.uki-profiles/.
"""
import struct
import subprocess
import sys


def sections(data):
    """PE sections in file order: (name, bytes)."""
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe:pe + 4] != b"PE\0\0":
        sys.exit("FAIL: not a PE file")
    count = struct.unpack_from("<H", data, pe + 6)[0]
    opt_size = struct.unpack_from("<H", data, pe + 20)[0]
    table = pe + 24 + opt_size
    out = []
    for i in range(count):
        off = table + 40 * i
        name = data[off:off + 8].rstrip(b"\0").decode("ascii", "replace")
        vsize, _, rsize, rptr = struct.unpack_from("<IIII", data, off + 8)
        out.append((name, data[rptr:rptr + min(vsize, rsize) if vsize else rsize]))
    return out


def profiles(secs):
    """[(profile text, cmdline text)] for each .profile and the .cmdline after it."""
    found, current = [], None
    for name, body in secs:
        if name == ".profile":
            if current is not None:
                found.append(current)
            current = [body.decode("utf-8", "replace"), ""]
        elif name == ".cmdline" and current is not None:
            current[1] = body.rstrip(b"\0").decode("utf-8", "replace")
    if current is not None:
        found.append(current)
    return found


def cpio_names(blob):
    """(names, end): file names of the newc cpio archives at the start of
    blob, and where they end (zero padding between archives skipped)."""
    names, pos = [], 0
    while True:
        nxt = pos
        while nxt < len(blob) and blob[nxt] == 0:
            nxt += 1
        if blob[nxt:nxt + 6] not in (b"070701", b"070702") or nxt + 110 > len(blob):
            return names, pos
        pos = nxt
        h = blob[pos:pos + 110]
        size = int(h[54:62], 16)
        nsize = int(h[94:102], 16)
        name = blob[pos + 110:pos + 110 + nsize - 1].decode("utf-8", "replace")
        pos = (pos + 110 + nsize + 3) & ~3
        pos = (pos + size + 3) & ~3
        if name != "TRAILER!!!":
            names.append(name)


def frame_end(blob, pos):
    """Where the zstd frame at pos ends (RFC 8878, 3.1.1), or None. Its
    blocks say their sizes, so nothing is guessed from the bytes around it:
    a frame may end with a zero just before the zero padding, and may have
    the magic of another frame inside its data."""
    if blob[pos:pos + 4] != ZSTD or pos + 5 > len(blob):
        return None
    flags = blob[pos + 4]
    single = flags >> 5 & 1
    size = (0, 2, 4, 8)[flags >> 6] or single
    at = pos + 5 + (not single) + (0, 1, 2, 4)[flags & 3] + size
    while at + 3 <= len(blob):
        head = int.from_bytes(blob[at:at + 3], "little")
        last, kind, length = head & 1, head >> 1 & 3, head >> 3
        if kind == 3:
            return None
        at += 3 + (1 if kind == 1 else length)
        if last:
            at += 4 * (flags >> 2 & 1)
            return at if at <= len(blob) else None
    return None


ZSTD = b"\x28\xb5\x2f\xfd"


def initrd_names(initrd):
    """Names in mkosi's initrd: uncompressed cpio archives (microcode, and
    this image's own: loading screen, own root, early start) and zstd
    compressed ones, in any order, possibly with zero padding between them."""
    names, pos = [], 0
    while initrd[pos:].strip(b"\0"):
        while initrd[pos] == 0:
            pos += 1
        more, end = cpio_names(initrd[pos:])
        if more:
            names += more
            pos += end
            continue
        end = frame_end(initrd, pos)
        if end is None:
            sys.exit(f"FAIL: initrd: neither an archive nor a whole zstd frame at byte {pos}"
                     f" of {len(initrd)} ({initrd[pos:pos + 8].hex()})")
        out = subprocess.run(["zstd", "-dcq"], input=initrd[pos:end], capture_output=True)
        if out.returncode != 0:
            sys.exit(f"FAIL: initrd: zstd could not unpack bytes {pos} to {end}:"
                     f" {out.stderr.decode('utf-8', 'replace').strip()}")
        names += cpio_names(out.stdout)[0]
        pos = end
    return names


MAC_KERNEL = "/EFI/alp-os-mac/linux.efi"
MAC_INITRD = "\\EFI\\alp-os-mac\\initrd"


def default_profile(secs):
    """Sections of profile 0 (what the default menu entry starts): those
    before the first .profile, replaced by any of the same name up to the
    second .profile."""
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


def older_macs(secs, entry_path, kernel_path, initrd_path):
    """[(ok, message)] for the older-Macs entry against the UKI."""
    eff = default_profile(secs)
    ucode = eff.get(".ucode", b"")
    want_initrd = ucode + b"\0" * (-len(ucode) % 4) + eff.get(".initrd", b"")
    # systemd-stub's mangle_stub_cmdline(): control characters are spaces.
    raw = eff.get(".cmdline", b"").split(b"\0", 1)[0].decode("utf-8")
    want_words = "".join(" " if ord(c) <= 0x20 or ord(c) == 0x7F else c for c in raw).split()
    keys = {}
    for line in open(entry_path, encoding="utf-8").read().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        key, _, value = line.partition(" ")
        keys.setdefault(key, []).append(value.strip())
    words = " ".join(keys.get("options", [])).split()
    # The one word of its own: which ESP this start came from.
    esp = [w for w in words if w.startswith("alp.esp=")]
    results = [
        (eff.get(".linux") and open(kernel_path, "rb").read() == eff[".linux"],
         "kernel equals the UKI's .linux section"),
        (eff.get(".initrd") and open(initrd_path, "rb").read() == want_initrd,
         "initrd equals the UKI's .initrd section" + (" (after .ucode)" if ucode else "")),
        (keys.get("efi") == [MAC_KERNEL], f"entry starts {MAC_KERNEL} as an EFI program"),
        (words == want_words + esp + [f"initrd={MAC_INITRD}"] and len(want_words) > 0,
         "options = the UKI's command line + alp.esp= + initrd=" + MAC_INITRD),
        (len(esp) == 1 and len(esp[0]) == 44, "options name the ESP they are on"),
        (any(w.startswith("roothash=") for w in words), "options carry the dm-verity roothash"),
        (not {"linux", "initrd", "sort-key"} & keys.keys(),
         "no linux/initrd/sort-key key (no LoadFile2 initrd; listed after the UKI)"),
        (keys.get("title") == ["ALP-OS (older Macs)"], "title is 'ALP-OS (older Macs)'"),
    ]
    return [(bool(ok), msg) for ok, msg in results]


def main():
    if sys.argv[1:2] == ["older-macs"] and len(sys.argv) == 6:
        secs = sections(open(sys.argv[2], "rb").read())
        ok = True
        for good, msg in older_macs(secs, *sys.argv[3:6]):
            if good:
                print(f"  ok: older-Macs entry: {msg}")
            else:
                print(f"  FAIL: older-Macs entry: {msg}", file=sys.stderr)
                ok = False
        sys.exit(0 if ok else 1)
    if len(sys.argv) < 4 or sys.argv[1] not in ("profile", "modules"):
        sys.exit(__doc__)
    data = open(sys.argv[2], "rb").read()
    secs = sections(data)
    ok = True
    if sys.argv[1] == "profile":
        want_id, word = sys.argv[3], sys.argv[4]
        hit = [c for p, c in profiles(secs)
               if any(l.strip() in (f"ID={want_id}", f'ID="{want_id}"') for l in p.splitlines())]
        if hit and word in hit[0].split():
            print(f"  ok: profile {want_id} starts with {word}")
        else:
            print(f"  FAIL: profile {want_id} with {word} on its command line not found", file=sys.stderr)
            ok = False
    else:
        initrd = b"".join(body for name, body in secs if name == ".initrd")
        have = set()
        names = list(initrd_names(initrd))
        for n in names:
            base = n.rsplit("/", 1)[-1]
            for ext in (".zst", ".xz", ".gz"):
                base = base.removesuffix(ext)
            if base.endswith(".ko"):
                have.add(base[:-3].replace("-", "_"))
        print(f"  initrd: {len(have)} kernel modules")
        for m in sys.argv[3:]:
            if m in names or m.replace("-", "_") in have:
                print(f"  ok: initrd has {m}")
            else:
                print(f"  FAIL: initrd lacks {m}", file=sys.stderr)
                ok = False
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
