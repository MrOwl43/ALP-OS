#!/usr/bin/env -S python3 -I
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Three texts and one jump of rEFInd's start file, and one check of it
(ADR 0065).

- The firmware tool is named "BIOS settings" (rEFInd has no setting for
  it; seen when the menu falls back to text).
- The line that counts says "Starting in 10 seconds".
- That line is drawn although the names are hidden: "hideui label" hides
  both, and the pictures carry the names already. MainMenuStyle() tests
  the setting once for this line; its jump over the drawing goes.
- A picture that a disk of the computer brings along (.VolumeIcon) is not
  used: it would stand in the menu without a name.

The start file keeps each text once, as UTF-16 that ends with a zero
character; the new text is not longer and the rest is filled with zeros, so
nothing in the file moves. Any other content stops the build.

The check: "showtools" clears the list of tools with SetMem(). The Ubuntu
and Debian build passes its arguments in the wrong registers, so nothing is
cleared and "About rEFInd", shut down and restart stay in the menu (field
report 0.3.4). The right call is searched for as machine code.
"""
import sys

TEXTS = (
    ("Reboot to Computer Setup Utility", "BIOS settings"),
    ("Automatic boot", "Starting"),
    (".VolumeIcon", ".AlpNoIcon"),
)
# xor r8d,r8d; mov edx,0xc0 (24 tools); mov r12d,1; lea rcx,[rip+...]
CLEARS_TOOLS = bytes.fromhex("4531c0bac000000041bc01000000488d0d")
# test byte [rip+HideUIFlags],2; jne +0x60; mov r15,rcx; call TextLineHeight.
# The four bytes of the address are left out of the search.
COUNT_TEST, COUNT_JUMP, COUNT_NEXT = b"\xf6\x05", bytes.fromhex("027560"), bytes.fromhex("4989cfe8")
NO_JUMP = bytes.fromhex("029090")


def count_is_seen(data):
    """The start file with the counting line always drawn."""
    at, found = data.find(COUNT_JUMP + COUNT_NEXT), []
    while at >= 0:
        if data[at - 6:at - 4] == COUNT_TEST:
            found.append(at)
        at = data.find(COUNT_JUMP + COUNT_NEXT, at + 1)
    if len(found) != 1:
        raise ValueError(f"expected the test for the counting line once, found it {len(found)} times")
    return data[:found[0]] + NO_JUMP + data[found[0] + len(NO_JUMP):]


def relabel(data):
    if data.count(CLEARS_TOOLS) != 1:
        raise ValueError("this rEFInd build does not clear its list of tools")
    for old_text, new_text in TEXTS:
        old = (old_text + "\0").encode("utf-16-le")
        new = (new_text + "\0").encode("utf-16-le").ljust(len(old), b"\0")
        if len(new) != len(old):
            raise ValueError("the new text is longer than the old one")
        if data.count(old) != 1:
            raise ValueError(f"expected '{old_text}' once, found it {data.count(old)} times")
        data = data.replace(old, new)
    return count_is_seen(data)


def self_test():
    texts = [(t + "\0").encode("utf-16-le") for t, _ in TEXTS]
    count = COUNT_TEST + b"1234" + COUNT_JUMP + COUNT_NEXT
    good = b"ab" + CLEARS_TOOLS + count + b"".join(texts) + b"cd"
    out = relabel(good)
    assert COUNT_TEST + b"1234" + NO_JUMP + COUNT_NEXT in out
    assert len(out) == len(good) and out[:2] == b"ab" and out[-2:] == b"cd"
    for old, new in TEXTS:
        assert (new + "\0").encode("utf-16-le") in out
        assert (old + "\0").encode("utf-16-le") not in out
    for bad in (b"", good + texts[0], good.replace(CLEARS_TOOLS, b""),
                good + count, good.replace(count, b"")):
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
