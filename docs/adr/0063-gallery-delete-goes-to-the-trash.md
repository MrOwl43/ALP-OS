<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0063 — A gallery delete only moves photos to the trash

- **Status:** Accepted 2026-12-23 (owner decision, 0.3); 120 days instead of 160 since 2027-01-02 (owner decision, demo 0.70)
- **Changes:** ADR 0014 (trash length was 30 days)
- **Spec reference:** block 8 (photos)

## Decision

1. Deleting in the photo gallery on the screen only moves photos to the photo service's trash.
   The trash keeps them **120 days** (`immich.json`), then they are removed automatically.
2. The kiosk gallery proxy (nginx, 127.0.0.1:8412) does not send `DELETE /api/assets` to the
   photo service. It sends it, same-origin only and with the console cookie, to alpd
   `DELETE /api/v1/live/gallery/trash`. alpd refuses `force` other than `false`, needs the
   console to be signed in and the backup not at risk, and accepts 1 to 1000 text ids.
   The query string is dropped, so `?force=true` cannot pass.
3. Emptying the trash early (or deleting for good) is refused in the gallery. It is done only in
   Settings > Gallery > Recycle bin: three confirmation screens, then the ALP-OS Password,
   checked again by alpd (`POST gallery/trash/empty`).
4. Phones cannot reach `gallery/trash`: on the home network phone.sock is reached only through
   `/alp/pair/v1/*`, and every DELETE there is refused.

## Consequences

- A mistaken delete can be undone for 120 days.
- Deleting photos frees no disk space until the trash is emptied or the 120 days pass. Full-disk
  messages should point to Settings > Gallery > Recycle bin (open item).
- A VM test of the signed-in path (force true 403, force false 200 and restorable, same-site
  403) is still to be added to T-GAL-01 (open item).
