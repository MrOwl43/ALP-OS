# UEFI variable store template

`edk2-i386-vars.fd.gz` is the blank UEFI variable store that QEMU ships as
`share/qemu/edk2-i386-vars.fd` (EDK II, BSD-2-Clause-Patent; see QEMU `edk2-licenses.txt`),
gzipped. Copied from Homebrew: QEMU emulator version 11.1.4.
sha256 of the unpacked file: `5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e`.

Why: some Windows QEMU packages ship the x86_64 firmware code without this file.
`run-local.py` uses it only when QEMU has none.
