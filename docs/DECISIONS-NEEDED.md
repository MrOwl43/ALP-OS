# Decisions needed from the owner

Open questions that block or shape work. Each has options, consequences and a
recommendation. Answered items move to an ADR.

Items 1–8 were answered on 2026-10-17 (`docs/adr/0005-owner-decisions-2026-10-17.md`).

## 9. Spec v0.5 wording: what the installer boots from (low priority)

Spec v0.5 says in Section 1.2 and block 1 that ALP-OS Installer is a hybrid
ISO, but Section 6 ("Install") and block 7 ("Installer") still say "A
bootable USB image" / "The USB image boots into the kiosk session". Per ADR
0006 the installer is the hybrid ISO and the USB image is ALP-OS Live. No
work is blocked: streams follow ADR 0006. Please adjust those two sentences
in the next spec edit.

## 10. Licences for the tunnel's building blocks (remote access, ADR 0033)

iroh, the tunnel library, uses a few small open source parts whose licences
are not on today's allowed list (MIT, Apache-2.0, Unicode, CC0). Counted on
2026-12-01: 11 of its 244 parts: ISC (the `ring` crypto library and two
helpers), BSD-3-Clause (the `curve25519-dalek` / `ed25519-dalek` signature
libraries and two helpers), Zlib (two data-structure helpers), BSD-2-Clause
(one build helper) and CDLA-Permissive-2.0 (`webpki-roots`, the list of web
certificate authorities used to check the relay's certificate). All are
permissive and fit the project's AGPL licence; none adds duties beyond
keeping the notice.

- Option A (recommended): allow them for the tunnel program only, named
  part by part (`tunnel/deny.toml`, each with its reason), so a new part
  with such a licence still needs a look. alpd's list stays as it is.
- Option B: no remote access through iroh (the licences cannot be avoided
  inside iroh).

Work continues on Option A; nothing ships before the owner's OK.

## 11. Where the relay runs (remote access, DECISION 1 of the plan)

Away from home, phones that cannot reach the home directly go through a
relay. It sees two internet addresses and encrypted packets, never a photo
or a key. Needed only for the real-phone test (trial step 2) and later the
product; development uses a relay in Docker and in CI.

- Option A (recommended): one small cloud server of ours with a public
  address and a name (a few dollars a month), running the open source
  `iroh-relay`, allowing only ids we approve.
- Option B: run the trial relay at home behind a forwarded port (free, but
  tests a path real families would not have).
