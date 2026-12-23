<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0067: Each product has its own update address and file names

- **Status:** Proposed 2026-12-23 (audit finding 11; the owner has not reviewed it).
- **Date:** 2026-12-23
- **Spec reference:** block 2; changes ADR 0026 items 6 and 7.

## Context

Two products are built from this repository: Live (frozen at 0.2.7) and the installed version (ADR 0028). Both asked
the same address (GitHub release `updates`) for the same file names (`alp-os_<version>...`), signed with the same key.
The release job always built Live. A stick with the installed version would have been offered Live as a normal update.

On 2026-12-23 the release `updates` held one version: Live 0.2.7 (0.2.70). Every test stick (0.2.8x to 0.2.95) runs a
higher number, so none was offered it.

## Decision

1. **The product is the image's `IMAGE_ID`:** `alp-os` (the installed version, unchanged) and `alp-os-live`.
2. **The transfer definitions use systemd's `%M` (`IMAGE_ID`)** for the address (`.../download/updates-%M/`) and for the
   file name (`%M_@v...`). The address keeps the products apart; the name does so even if files land in the wrong place,
   because the signature is the same for both. The names on the stick itself (slot labels, start files) stay.
3. **`tools/update-files.sh` reads the product from the image** (the os-release text in its start file), not from its
   caller, so files cannot be labelled as another product.
4. **The release job is told the product** (`release_product`: `installed`, the default, or `live`). It stops when
   the product's release name is another one ("ALP-OS alpha 0.3", "ALP-OS Live alpha 0.2.71"; each profile has its own
   `image/mkosi.profiles/<profile>/extra/usr/lib/alp/release`, which also gives the version of the image),
   and the publish job signs only a list that holds nothing but that product's files. Test builds and
   `just build-image` keep their default.
5. **The old address `updates` is never written again.** Sticks of both products up to 0.2.95 ask it, for the same
   names, so any new file there would be offered to the wrong ones.

Checked with systemd 257 (Debian trixie): `%M` works in `Path=` and `MatchPattern=`; with both products in one signed
list each `IMAGE_ID` sees only its own version, and an unknown one sees none.

## Consequences

- **Sticks up to 0.2.95 are never offered another update.** They are written once more with a newer image.
- Until a product's first release with update files, its address does not exist (404); the screen then says that there
  are no update files for this ALP-OS yet.
- A Live stick cannot become the installed version by an update, on purpose.
- **Condition for the first release of the installed version:** T-UPD-01 to 05 are green with that product on a stick (CI
  group `installed-update`). Until 2026-12-23 they ran with Live only.
- Not chosen: two sets of transfer files, one in each profile (the same six files kept in step by hand); a key per
  product (two secrets to guard; possible when the alpha key is replaced).
