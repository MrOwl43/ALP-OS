# ADR 0039: Readable photo layout, gallery access and local search

Status: Accepted (owner decision 2026-12-12)

## Decisions

1. **Layout.** Photos stay in a readable folder structure of device and date, so the archive can be read without the gallery. Every drive also gets one extra folder for the system and its files. The gallery's storage template is turned on for this (see the Files and import plan). Later a Finder-like Files view opens this structure, and the Secret folder too. On Home a "Files" button with a folder icon sits next to the "Photo Gallery" button.
2. **Gallery access.** For now only the phone that is currently paired can open the gallery. Later a dedicated sign-in is added: password plus a physical slide approval on the server itself. Every device that connects for the first time must be approved by the server. A paid tier may later also allow approval from a master phone.
3. **Search.** Local smart search ("dog", "beach") runs on any computer whose hardware can run a local model. Several model sizes are offered, for low and high hardware. Where the hardware is too weak, search falls back to metadata only. Later, a low-resource smart index built while the system is idle is possible.

## Consequences

- Screens for the Files button, device approval and the search setting need flow diagrams before any code.
- The storage template changes where Immich writes originals: needs a migration plan and a VM test before it is switched on.
- Model files must be pinned and license-checked before they ship.
- 2026-12-22 (owner decision): for 0.3 the photos from phones keep the photo service's own layout on the disk. Files shows them by year, month and day; see ADR 0051, "what Files shows".
