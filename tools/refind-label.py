#!/usr/bin/env -S python3 -I
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Name rEFInd's firmware tool "Reboot into BIOS / UEFI" (ADR 0065).

rEFInd has no setting for this text. The start file keeps it once, as
UTF-16 text that ends with a zero character; the new text is shorter and the
rest is filled with zeros, so nothing in the file moves. Any other content
(a new rEFInd version) stops the build instead of guessing.
"""
import sys

OLD = "Reboot to Computer Setup Utility"
NEW = "Reboot into BIOS / UEFI"


def relabel(data):
    old = (OLD + "\0").encode("utf-16-le")
    new = (NEW + "\0").encode("utf-16-le").ljust(len(old), b"\0")
    if len(new) != len(old):
        raise ValueError("the new text is longer than the old one")
    if data.count(old) != 1:
        raise ValueError(f"expected the text once, found it {data.count(old)} times")
    return data.replace(old, new)


def self_test():
    old = (OLD + "\0").encode("utf-16-le")
    out = relabel(b"ab" + old + b"cd")
    assert len(out) == len(old) + 4 and out[:2] == b"ab" and out[-2:] == b"cd"
    assert out[2:-2].decode("utf-16-le").rstrip("\0") == NEW
    for bad in (b"", old + old):
        try:
            relabel(bad)
        except ValueError:
            continue
        raise AssertionError("a wrong file was accepted")
    print("ok: refind-label")


def main():
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    if len(sys.argv) != 2:
        sys.exit("usage: refind-label.py <refind_x64.efi> | --self-test")
    with open(sys.argv[1], "rb") as f:
        data = f.read()
    try:
        data = relabel(data)
    except ValueError as e:
        sys.exit(f"refind-label: {sys.argv[1]}: {e}")
    with open(sys.argv[1], "wb") as f:
        f.write(data)


if __name__ == "__main__":
    main()
