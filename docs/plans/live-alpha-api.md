<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# ALP-OS Live alpha — console API (`/api/v1/live/...`)

Status: contract for UX and QA, 2026-10-19 (lead developer). Changes are
listed here, newest first, before the code changes.

- 2026-12-05 (ADR 0033 §16, same phone paired again; additive):
  `pair/v1/request` takes an optional `phone_ref` (64 hex characters,
  upper case accepted; anything else: `pair.phone_ref`). Approving such a
  request removes listed phones with the same `phone_ref`, as
  `pair/revoke` does. `state.pairing.pending[]` gains `again: true|false`
  (a listed phone has this request's `phone_ref`). `state.pairing.devices[].added`
  (RFC 3339, already sent) is now shown on the Phones page.
- 2026-12-01 (T79, remote access, ADR 0033; additive, feature `tunnel`):
  1. Pairing: the QR URI gains `tid=<home tunnel id>` and, when a relay is
     set, `r=<relay URL>`. `pair/v1/request` takes an optional
     `tunnel_id` (the phone's iroh endpoint id: 64 lower-case hex
     characters, as iroh prints it; anything else: `pair.tunnel_id`). `state.pairing.devices[]`
     gains `remote: true|false` (a tunnel id is registered).
  2. Identity (`/.well-known/alparchive/identity` and `pair/v1/status`)
     gains `tunnel: {id, relay, seq, sig}`; `sig` is K_id's Ed25519
     signature (base64) over
     `"alparchive-tunnel-v1\n<K_id>\n<id>\n<relay>\n<seq>\n"` (`relay` ""
     when none). Phones refuse a lower `seq` than one they have seen.
  3. `state.tunnel`: `{on, relay, status, phones}`; `status` is `off`,
     `starting`, `online` or `relay_unreachable`; `phones` is the number of
     phones connected now. Locked view: `{on, status}` only.
  4. `POST tunnel {on, relay?, password?}` → `{tunnel}`; `password` (the
     ALP password) is required whenever `on` is true (`password.wrong`,
     `password.wait`; `tunnel.no_password` when no password was chosen). `relay` is an `https://` URL
     or `""` for our default relay; errors `tunnel.relay` (not a valid
     https URL), `tunnel.no_relay` (on, but no relay known),
     `tunnel.not_ready` (index not open). Turning it on starts
     `alp-tunnel.service`; off stops it.

- 2026-11-14 (additive): feature `connection_check` says that `GET
  phone/connection` exists; the console shows its answer in plain lines
  under "My phone cannot connect". No change to the answer itself.
- 2026-11-14 (T09, the rest; additive, feature `setup_progress`):
  `POST setup/progress {complete?: true, skipped?: [..]}` answers
  `{setup}`. `skipped` replaces the kept list; each name is one of
  `network`, `password`, `where`, `recovery`, `phone` (anything else:
  `422 setup.invalid`, nothing changes). `complete: true` is the same as
  `setup/finish`; it cannot be taken back except by Start over. `state.setup`
  becomes `{finished, complete, skipped}` (`complete` equals `finished`). The
  list is kept on the stick in `/var/lib/alp/live/setup-skipped` (written
  atomically, checked again when read); Start over removes it. Allowed
  exactly where `setup/finish` is allowed.
- 2026-11-14 (T62, security review S1; additive): the identity at
  `/.well-known/alparchive/identity` and in `pair/v1/status` (approved)
  gains `seq` (the CA's number on this stick, from 1, one more for every
  new CA) and `endorsement2`: K_id's Ed25519 signature (base64) over
  `"alparchive-ca-endorsement-v2\n<id>\n<ca>\n<seq>\n"`. `v` stays 1 and
  `endorsement` (v1) stays while phones with the first app are in use. A
  phone keeps the highest `seq` it has seen and refuses a lower one.
- 2026-11-14 (T63, security review B3; no API change): once a day, while
  the clock was set from the network (`clock.synced`), alpd signs out phone
  sessions the photo service has not seen for 60 days and writes each
  removal to the journal. The phone signs in again with the ALP password.
- 2026-11-16 (0.2.7; additive; ADR 0026): feature `update`, a new version
  without writing the stick again. `state.update` is `{supported, current,
  checked, newer, error, job}`: `supported` is false on a stick without
  update slots (under 28 GiB, or first started before 0.2.7) and on an
  installed computer (docs/plans/installed-updates.md); `current` is
  the running version as people read it (`0.2.7`); `newer` is `null` or
  `{version, state}` with `state` `available` (on the server), `installed`
  (on the stick, the next start uses it) or `failed` (it was tried three
  times and never became healthy; the stick stays on `current`); `error`
  is the last failure (`update.offline`, `update.bad_signature`,
  `update.failed`). `POST update/check` (`{}`) asks the update server and
  `POST update/apply` (`{}`) downloads and writes the version the last check
  found; both answer `202 {job}` (`update.check`, `update.apply`, with
  `percent` while writing) and are followed in `state.update`. `409
  update.busy`, `409 update.unsupported`, `409 update.none` (nothing to
  install), `409 archive.busy` (a disk job runs), `409 update.running`
  (`power/off` while a version is being written). The running system is
  never changed; `power/off` with `restart` starts the new version.
- 2026-11-15 (0.2.6 field report; additive; ADR 0024):
  1. Feature `clock_sync`: `state.clock.synced_at` is the time (seconds
     since 1970) the network last set the clock, or `null`. `POST
     clock/sync` (`{}`) asks a time server again and answers `202` with the
     `clock` block; a new `synced_at` in the state is the result.
  2. Feature `clock_base`: `POST clock/base` with `{"local": true}` says the
     computer's hardware clock holds local time in `prefs.time_zone`
     (`false`: UTC). alpd moves the system clock to match and answers
     `{clock, prefs}`; `prefs.clock_local` keeps the answer for the next
     start and cannot be set through `prefs`. `state.clock.base` is
     `"local"`, `"utc"` or `null` (not answered since this start).
     `409 clock.synced` once the network set the clock, `409 clock.no_zone`
     for `local` without a time zone.
  3. Feature `lock_hide`: `prefs.lock_hide` is a list out of `phones`,
     `network`, `space`, `backup`. A locked console does not get those
     details at all (devices and their number; the Wi-Fi name; free and
     total room; photo count and last upload), and `state.console.hidden`
     repeats the list so the lock screen can say what is hidden.
  4. `state.immich.state` stays `ready` for up to ten minutes while the
     photo service is running but too busy to answer (a video backup on a
     slow disk); a stopped or failed service still shows at once.
- 2026-11-14 (0.2.5-test1 field report: Photos could not be shown on the
  console; the gallery layer of the 0.2.4 plan was never built; additive,
  feature `gallery_session`):
  1. `state.immich.gallery_url` is `http://127.0.0.1:8412/` once the photo
     service is ready and the family account exists, else `null`. nginx
     serves the web gallery there (loopback only, the delete guard of 443).
  2. `GET gallery/gate` is for that nginx only (`auth_request`): `200` with
     the header `X-Alp-Gallery-Key` (and `X-Alp-Live-Line-Key`, for the page's live line alone) while the console is signed in, `401`
     otherwise and for every request that carries `Sec-Fetch-Site` or
     `Origin` (every browser request). It does not count as use of the
     console. The browser never holds a credential of the photo service.
  3. The kiosk may no longer open `http://127.0.0.1:2283` (URL allow-list,
     `frame-src`).
- 2026-11-14 (0.2.5-test1 field report: the computer's clock ran ahead of
  the phone's, so its new certificates were "not valid yet" there; additive,
  feature `clock`):
  1. `state.clock` is `{now, synced}`: `now` is the computer's time in
     seconds since 1970 (UTC); `synced` is true once the clock was set from
     the network in this start (systemd-timesyncd). `GET phone/connection`
     carries the same `clock` block.
  2. `state.prefs.time_zone` is a tz database name or `null` (UTC), set
     through `POST live/prefs`. Only the console shows times in it; the
     system clock and everything stored stay in UTC. A value that is not
     shaped like a zone name gets `422 prefs.invalid`.
  3. `alp-live-tls` starts the CA and the server certificate one day before
     the computer's time (no API change).
- 2026-11-08 (0.2.5 field report: phone refused the certificate; additive):
  1. `POST pair/open` refuses with `pair.certificate_not_served` (plain
     message) while nginx does not yet send a certificate naming every
     address in the QR; alpd checks what nginx really sends and restarts it
     when it differs from the file. No QR is made then.
  2. `POST phone/pair`: the same check; when it fails, `ready` is false,
     `immich.reason` says why, and `qr_text`/`qr_svg` are `null` (they are
     `null` too whenever `ready` is false). The certificate page fields are
     unchanged.
  3. New `GET phone/connection` (signed in) → `{addresses, ports: [{name,
     wifi, carrier, address}], index_open, only_paired_phones, nginx_active,
     certificate: {sha256, names}, ca_sha256, served: [{address, answers,
     sha256, names, same_as_file, names_address, ok}], refused_requests:
     [journal lines of nginx.service, plain text only]}`: what a phone meets on each address, for a
     connection check screen. Opens one TLS connection per address.
- 2026-10-30, third change (ADR 0016 level 3; additive): `POST
  archive/create` takes `alp_password` (not with `serious`): the archive is
  also bound to it (`password.conf`), so `POST archive/recover {partuuid,
  alp_password}` reopens it on another stick with the password alone. Every
  correct password typed later re-binds it (a new stick's password too).
  The setup recovery-code step comes only with strong protection.
  `archive.password_reopen`: whether that binding exists (the UI reminds
  to type the password once when it does not). An archive made with strong
  protection is marked (`ALPArchive/strong`) and never gets one; wrong
  passwords on `archive/recover` count with the password back-off.
- 2026-10-30, second change (T40; additive): `POST recovery/check
  {recovery_key, passphrase?}` → `{opens: true|false}`: whether the typed
  words open this archive (a copy of `recovery.conf` in /run is re-wrapped
  and thrown away; nothing changes). Wrong answers count with the password
  back-off (`password.wait`). Errors as `archive/recover`.
- 2026-10-30 (0.2.4, phone pairing, ADR 0017; additive):
  1. Console (signed in, index open): `POST pair/open` → `{uri, qr_svg,
     expires_in}` (5-minute window, new single-use token); `POST pair/close`;
     `POST pair/approve {id}` → `{device}`; `POST pair/reject {id}`;
     `POST pair/revoke {serial}`; `POST pair/strict {on}` (only paired
     phones may use the Immich API).
  2. Phone (through nginx `POST /alp/pair/v1/request|status`, no cookie):
     `pair/v1/request {token, name, model, os, csr}` → `{id, code}` or
     `pair.token` (wrong, used or expired token), `pair.csr`;
     `pair/v1/status {id}` → `{state: pending, code}` | `{state: approved,
     certificate, ca_cert, identity}` | `{state: rejected}` | `unknown`.
  3. State `pairing: {window_seconds, pending: [{id, name, model, os,
     code}], devices: [{serial, name, model, os, added, revoked}], strict}`;
     locked view: `pending` and `devices` empty.
  4. `GET https://<address>/.well-known/alparchive/identity` (nginx):
     `{v, alg: "ed25519", id, ca, endorsement, ca_cert}`.
- 2026-12-23 (pairing waits for the gallery, ADR 0017 addendum; additive):
  1. `POST pair/open` also refuses with `pair.gallery_ask` (2026-12-24), `pair.gallery_starting`,
     `pair.gallery_stopped`, `pair.password_late` or `space.full` (409) until the photo service
     answers and the phone password is made. State `pairing.wait`: `null`
     or `{key, message}` of that refusal; clients ask again by themselves.
  2. The approved `pair/v1/status` answer carries `photo_service` and, when
     the phone password is made, `sign_in: {email, password}` for the app to
     sign in by itself. One password serves all phones. Never log it. The
     answer repeats for 5 minutes after the approval; once the phone is
     removed it is `unknown`. `pairing.wait` can also be `pair.no_archive`.
- 2026-10-28, second change (T35, protection levels, ADR 0016; additive):
  1. `POST password/setup` takes `"protection"`: `"none"` (no password;
     `password` may be `""` or absent), `"console"` (a password for the
     console only), or absent / anything else (the encrypted index, as
     before). `none` and `console` keep everything unencrypted: a plain
     index on the stick and the plain folder `ALPArchive/files` on the
     backup disk.
  2. `lock.protection`: `null` before setup, then `"none"`, `"console"`,
     `"password"` or `"strong"` (serious encryption chosen).
  3. With `none` the console needs no sign-in, and `phone/pair` returns
     the random phone password in `password` with `uses_main_password:
     false`.
  4. `POST archive/create` with a password (strong protection) on an
     unprotected stick answers `archive.serious_plain`.
  5. `POST reset` keeps an unprotected archive's photos on the
     backup disk (only its id file is removed).
- 2026-10-28 (T33, which devices are connected; additive):
  1. `phone.devices`: the family's signed-in devices, most recently seen
     first: `[ { "id": "<Immich session id>", "name": "Pixel 8", "os":
     "Android", "kind": "phone" | "tablet" | "browser", "app_version":
     "3.3.3" | null, "last_seen": "<ISO 8601>" } ]`. The console's own
     gallery (a Linux browser session) is not listed. `last_seen` is
     updated by Immich about once an hour. `phone.paired` and
     `phone.phones` now count these devices (before, every Immich session,
     so the console's gallery login counted as a phone).
  2. `phone.connected_now`: home network addresses with an open connection
     to port 443 right now, e.g. `["192.168.1.50"]` (Immich keeps no
     address per device; an open phone app keeps a connection).
  3. `POST phone/devices/remove` `{ "id": "<session id>" }`: signs that
     device out (it must sign in again with the ALP password). `200 {}`;
     `phone.device_unknown` for an unknown id. Needs the archive open.
  4. Locked view: `connected_now` is `[]`, `devices[].id` and
     `devices[].app_version` are `null`, `devices[].name` is masked.
  5. `system.release` (T31): the image's name and version, e.g. "ALP-OS
     Live alpha 0.2.3", or `null`.
- 2026-10-26 (owner's alpha 0.2 hardware test, tasks T14, T15, T16, T18,
  T21, T23, T25; systems developer). All additive except items 1, 3 and 4.
  1. **Shutdown with steps (T15).** `POST power/off` now answers
     `202 { "job": Job }` (was `{}`). alpd shuts down in order by itself:
     job id `power.off` (or `power.restart` with `{ "restart": true }`),
     steps `immich` 10 ("Stopping the photo service…"), `archive` 40
     ("Closing the archive safely…"), `index` 70 ("Locking the index…"),
     `saving` 85 ("Saving everything to the disks…"), `off` 100 ("Turning
     off now…" / "Restarting now…"). Every step has a time limit (at most
     about 75 s in all, then it goes on regardless); a step that did not
     finish shows `message` "… took too long; going on." and the shutdown
     continues. If the computer is still on 90 s after the power-off
     request to the system, it is forced off. New state block
     `power: { "state": "on" | "stopping", "job": Job | null }`. A second
     call while stopping answers `202` with the same job. While
     `power.state` is `stopping` the UI shows "Shutting down…" with
     `job.message` and must expect requests to fail (alpd stops last):
     keep showing the last message. The job's `can_cancel` is `false`.
     Free route as before (works on the lock screen). Each
     shutdown adds a few lines to `shutdown-log.txt` on the stick's
     ALP-REPORT drive (steps and their seconds; no names or secrets).
  2. **Addresses everywhere (T14).** New `network.addresses`: every home
     network IPv4 address of this computer, wired first, e.g.
     `[ { "address": "192.168.1.23", "url": "https://192.168.1.23",
     "port": "enp3s0", "kind": "wired" } ]`; `[]` when offline.
     `network.address` stays (the first one). Shown also on the lock
     screen (the locked view keeps it).
  3. **`phone/pair` always answers 200 with the address (T14, T23).**
     Body `{}` or `{ "password": "…" }` (the main ALP password). It no
     longer fails with `409 archive.not_open`, `409 network.offline`,
     `503 immich.starting` or `500 immich.failed`: those become a reason
     in the answer, so the address can always be shown and typed.
     ```json
     { "ready": false, "needs_password": false,
       "server_url": "https://192.168.1.23",
       "addresses": ["https://192.168.1.23", "https://10.0.0.5"],
       "email": "family@alparchive.local", "password": null,
       "uses_main_password": true,
       "immich": { "state": "starting",
                   "reason": "The photo service is still starting. Unpacking the photo service for the first time (about 2.5 GB): part 2 of 3…" },
       "qr_text": "https://192.168.1.23", "qr_svg": "<svg…>",
       "certificate_sha256": "AB:CD:…", "certificate_url": "http://192.168.1.23/",
       "certificate_qr_svg": "<svg…>" }
     ```
     `ready`: a phone can sign in now (Immich `ready` and the family
     account uses the main password). `immich.state`: as `immich.state`
     in `GET state`; `immich.reason`: one plain sentence why it is not
     ready (or `null`). `needs_password: true` (with `ready: false`) when
     Immich is ready but the family account does not use the main
     password yet and alpd has not seen it since starting: ask for the
     main password and call `phone/pair` again with it. `server_url`,
     `qr_text`, `qr_svg`, `certificate_url`, `certificate_qr_svg` are
     `null` only when there is no address (`addresses` `[]`, reason says
     to connect a cable or Wi-Fi). `certificate_sha256` is `null` until
     the certificate exists. Errors left: `403 password.wrong`,
     `429 password.wait` (only with `password`), `400 request.json`,
     `409 locked`, `401 console.locked`.
  4. **No family password any more (T23).** Phones sign in to the Immich
     app with `email` (`family@alparchive.local`) and **the main ALP
     password**. `password` in the pair answer is always `null`;
     `uses_main_password` is `true`. alpd sets the family account's
     password to the main password whenever it is typed (`password/setup`,
     `unlock`, `console/signin`, `password/check`, `phone/pair` with
     `password`) and Immich is ready (it waits for Immich up to 45
     minutes, in memory only); a future "change password" does the same.
     Phones signed in with the old family password stay signed in.
     **`POST phone/reset` answers `410 phone.reset_gone`** ("Phones now
     use your ALPArchive password."); `400 phone.password` is gone.
  5. **Battery (T18).** New `system: { "battery": null |
     { "percent": 87, "charging": true } }` (`null` on computers without
     a battery). Read in the background every 30 s since alpha 0.2.2
     (T28; a laptop's battery can answer slowly). `charging`: plugged in
     (charging, full, or held below full by the computer).
  6. **This computer (T25).** New `hardware.specs` (read once at start):
     ```json
     { "cpu": { "model": "Intel(R) Core(TM) i5-12500H", "threads": 16 },
       "memory_bytes": 16777216000,
       "disks": [ { "name": "nvme-Samsung_SSD_980_…", "model": "Samsung SSD 980", "size_bytes": 512110190592,
                    "kind": "nvme", "internal": true, "system": false } ],
       "graphics": [ { "vendor": "Intel", "pci_id": "8086:46a3" } ],
       "network": [ { "name": "wlan0", "kind": "wifi", "driver": "iwlwifi", "usb": false, "working": true } ],
       "tpm": "2.0", "uefi": true, "secure_boot": false,
       "battery": { "model": "L20M4PC1", "health_percent": 91 } }
     ```
     `disks[].name`: the disk's `/dev/disk/by-id` name (long; show
     `model` first). `disks[].kind`: `nvme` | `sata` | `usb` | `virtio` | `other`;
     `system`: the stick ALP-OS runs from. `tpm`: `"2.0"` | `"1.2"` |
     `null`. `secure_boot`: `true` | `false` | `null` (unknown).
     `battery`: `null` without a battery; `health_percent` (full charge
     now against when new) may be `null`. Locked view: `hardware.specs`
     stays (no names in it).
  7. **Gallery in the kiosk (T16).** New `immich.console_url`:
     `"http://127.0.0.1:2283/"` while `immich.state` is `ready`, else
     `null`: the Immich web gallery on this computer only (loopback; the
     kiosk's browser now allows exactly this address besides the
     console). Do not link the kiosk to `https://<address>` (port 443
     serves only the phone app's API). Immich v3.3.3 sends no
     `X-Frame-Options` and no CSP by default (its helmet middleware is
     off unless `IMMICH_HELMET_FILE` is set; we do not set it), and the
     console's CSP now has `frame-src http://127.0.0.1:2283`, so the UI
     shows the gallery in an `<iframe>` below ALPArchive's own top bar
     (home button = the way back), with
     `sandbox="allow-scripts allow-same-origin allow-forms allow-downloads"`
     (no `allow-top-navigation`: Immich cannot replace the console).
     Sign in there with `family@alparchive.local` and the main password.
  8. **Why it takes long (T21).** New `immich.detail`: one plain sentence
     while `immich.state` is `starting` (else `null`), e.g. "Unpacking
     the photo service for the first time (about 2.5 GB): part 2 of 3,
     1.1 GB of 2.5 GB…", "Starting the photo service…", and after 3
     minutes "Still starting: the first start sets up the photo database.
     This can take a few minutes more." New `immich.seconds_starting`
     (seconds since alpd saw it starting, or `null`). Show `detail`
     under the waiting text.

- 2026-10-25 (task T03, Immich in the image, ADR 0015; Immich developer):
  1. **The admin may choose the family password.** `POST live/phone/reset`
     body may be `{ "password": "…" }` (6–64 characters, no space at the
     start or end, no control characters): the family account gets exactly
     this password. Without it (body `{}`) a new short one is made as
     before (a common word and 4 digits, e.g. `river-4821`). New error
     `400 phone.password`. Phones already logged in stay logged in.
     `phone/pair` is unchanged (the same password on every call; until
     2026-12-24, ADR 0073).
  2. **`certificate_sha256` is the device's own certificate authority**
     (the file the phone installs once from `certificate_url`, i.e.
     `http://<address>/alparchive.crt`, name-constrained to
     `alparchive.local` and private IPv4 ranges). It stays the same when
     the address changes: the HTTPS server certificate under it is renewed
     by itself. The certificate page (port 80) and HTTPS (443) answer only
     while Immich runs (`immich.state` not `off`).
  3. `immich.state` is `off` while the index or the archive is closed;
     `starting` until Immich answers (the first start of a new archive
     sets up the database and can take a few minutes).

- 2026-10-24, third change (owner requirements for ALPHA 0.2, storage v2,
  ADR 0014; storage developer):
  1. **No big archive file any more.** A new archive is an encrypted
     folder (`ALPArchive/data`, gocryptfs) that grows as photos arrive.
     `archive/create` body is `{ "partuuid": "…" }`; `size_bytes` may
     still be sent and is ignored. Candidate fields `default_size_bytes`,
     `min_size_bytes` and `max_size_bytes` stay for old clients (meaning:
     the room the archive can grow into); the UI should drop the size
     chooser and show `free_bytes`. `archive.size_bytes`/`free_bytes` are
     the backup disk's size and free space.
  2. **New job steps** of `archive.create`: `preparing` 5 (incl. repair),
     `checking` 8–40 (health check, then a 256 MiB write/read test with
     `bytes_done`/`bytes_total`/`bytes_per_second`; message e.g.
     "Checking the disk: 120 MB of 256 MB at 18 MB/s…"), `encrypting` 60,
     `formatting` 80, `done` 100. `reserving` is no longer used. Cancel
     works in every step before `done` (it deletes only the test file and
     the unfinished `ALPArchive/data` folder it made itself).
  3. **New failure codes** (`error.code` of a failed job): `ALP-STO-115`
     the disk writes slower than 3 MB/s, `ALP-STO-116` the read/write test
     failed (possible faulty drive), `ALP-STO-117` the disk's own health
     check (SMART) reports a problem, `ALP-STO-118` the automatic repair
     did not work, `ALP-STO-119` preparing (erasing) the disk failed,
     `ALP-STO-120` this disk cannot be prepared. `ALP-STO-110`…`114` keep
     their steps; `ALP-STO-111` (writing) is not used by new archives.
  4. **Automatic repair.** A disk that was not removed safely (exFAT/NTFS
     dirty flag) is no longer refused: the candidate is `usable: true` with
     new fields `repair: true` and `note` ("This disk was not removed
     safely last time. ALPArchive will repair it first."), and the job
     repairs it (message "This disk was not removed safely last time.
     Repairing it first…"). The same happens when the archive is opened at
     start-up. Only a failed repair is an error (`ALP-STO-118`).
     `ALP-STO-108` is no longer returned. Every candidate has `repair`
     (`false` unless so) and `note` (`null` unless so).
  5. **Prepare this disk.** Every candidate has new fields `disk_id`
     (e.g. `sdb-17`: the disk as plugged in this time) and `can_prepare`
     (`true` when the whole disk may be erased and formatted as exFAT: an
     external disk with nothing usable on it, no `ALPArchive` folder, no
     operating system, not write-protected, and every partition FAT32,
     unknown, or unreadable). New `POST live/disks/prepare` (below). While
     it runs, the shared archive job slot holds it (`archive.job.id` =
     `disk.prepare`; `archive.state` stays `none`).
  6. **Recovery code storage (T02 seam).** `recovery/create` binds the 15
     words to new archives (`409 recovery.not_ready` is no longer returned
     for them). Archives made before this change keep their 64-letter key;
     binding words to them fails with the message "This archive was made
     with an earlier test version: its 64-letter recovery key still works.
     Recovery words need a new archive." (T02 maps it to
     `409 recovery.old_archive`). `archive/recover` with 15 words opens new
     archives; with the 64-letter key, old ones.
  7. `candidates[].has_archive` is also true for a new-style `ALPArchive`
     folder; `archive/recover` opens both kinds.

- 2026-10-24, second change (owner decision 2026-10-24 "passwords and
  codes", task T02, ADR 0013; lead). Word counts tell the codes apart.
  1. **One main password.** The admin password opens everything (unchanged
     endpoints). With a TPM chip the index opens by itself, unless the
     archive was made with serious encryption (item 4).
  2. **Recovery code: 15 words** (BIP-39 English, 160 random bits +
     checksum) instead of the 64-letter recovery key.
     `POST recovery/create` body `{}` or `{ "passphrase": "…" }`
     (required, 8–128 characters, when `archive.serious` is true) answers
     `{ "words": [15 words], "recovery_key": "w1 w2 … w15",
     "qr_text": "alparchive-recovery:1:w1-w2-…-w15", "qr_svg": "<svg…>" }`.
     The code is never stored; the passphrase is never shown back.
     **Storage v2 binds it to the archive** (`alp_live::recovery::bind`);
     until that lands, `recovery/create` answers
     `409 recovery.not_ready` and shows no code (a code that would not
     open anything is never shown). New error: `400 recovery.passphrase`
     (missing or not 8–128 characters).
     `POST archive/recover` body `{ "partuuid", "recovery_key",
     "passphrase"? }`: `recovery_key` is the 15 words (any case, spaces or
     dashes) or the old 64-letter key (alpha archives made before this
     change keep working). Errors: `400 recovery.chain_code` (8 words:
     "This is a chain code …"), `400 recovery.word_count`,
     `400 recovery.word_unknown` (+ `index`, 1-based),
     `400 recovery.checksum`, `400 recovery.format` (neither words nor an
     old key), `400 recovery.passphrase`. With 15 valid words the
     `archive.recover` job starts and, until storage v2, fails with
     `recovery.not_ready`.
  3. **Chain code: 8 words** (88 bits: 80 random + 8-bit checksum, ADR
     0013) instead of 24; never an encryption key. `chain/create` and
     `chain/code` return 8 `words`, `qr_text` `alparchive-chain:2:w1-…-w8`.
     A chain made before keeps its 24 words (shown and accepted as
     before). `chain/join` errors: `400 chain.recovery_code` (15 words:
     "This is a recovery code …"), `400 chain.word_count`,
     `400 chain.word_unknown` (+ `index`), `400 chain.checksum`, and
     **`429 chain.wait`** (+ `retry_after_seconds`): after 5 wrong codes
     each try waits 30 s, doubling up to 1 hour.
  4. **Serious encryption** (optional, chosen at archive creation):
     `archive/create` body may add `"serious": true` and then needs
     `"password"` (the admin password; same back-off as sign-in; errors
     `403 password.wrong`, `429 password.wait`). Before the job starts
     the TPM key slot of the index is removed and auto-unlock stays off
     (`lock.tpm` = new value `disabled`: the password is typed at every
     start); the recovery code then also needs the passphrase. New field
     `archive.serious` (`true` | `false`).

- 2026-10-21 (owner field bug: "Creating your locked archive" stopped at
  55 % "Making room…" on an 8 GB exFAT USB stick; lead):
  1. **Job progress with bytes and speed.** The Job object has new fields
     (all may be `null`): `bytes_done`, `bytes_total` (space reserved so
     far, really on the disk, not only in memory), `bytes_per_second`,
     `seconds_left`, `seconds_running`, `seconds_since_progress` and
     `can_cancel`. They are computed when `GET state` is answered, so they
     change every second. While reserving, `message` reads e.g. "Reserving
     space: 3.2 GB of 7.4 GB at 4.1 MB/s, about 18 minutes left." and is
     updated about every second. After 60 s without progress `message`
     becomes "Still working: the disk has not answered for 2 minutes. Keep
     it plugged in, or press Cancel." The UI should show `message` during
     `reserving` (done minimally in ui/live/app.js by the lead).
  2. **Cancel.** New `POST archive/cancel` (below). New job states
     `cancelling` (still counts as running: `archive.state` stays
     `creating`) and `cancelled` (`archive.state` back to `none`, no error).
  3. **Every failed step has a code.** A failed `archive.create` job has
     `error.key = archive.failed` and `error.code`: `ALP-STO-110` preparing
     the disk, `ALP-STO-111` writing failed, `ALP-STO-112` the disk stopped
     answering (a step ran past its time limit), `ALP-STO-113` locking
     (encryption), `ALP-STO-114` setting up the archive; a refusal found
     while preparing keeps its own code (`ALP-STO-100`…`109`). Every step
     has a time limit; nothing waits forever.
  4. **Smaller default size.** `default_size_bytes` = the smaller of
     `max_size_bytes` and 16 GB on exFAT and NTFS, 64 GB on ext4. Any size
     up to `max_size_bytes` can still be chosen. An unfinished
     `archive.alp.partial` from an earlier try counts as free space (it is
     reused or cut down).
  5. **`archive/candidates` returns `409 archive.busy`** while a job runs
     (looking mounts the disks).
  6. **Field logs.** Job updates go to the journal with the prefix
     `ALP-JOB` (every step change, at least every 15 s, and the end with
     code). New `alpctl live diag` saves `diag-<machine>-<time>.txt` on the
     stick's ALP-REPORT drive: last job status, disks, loop devices, memory,
     alpd's job/archive lines and the kernel's disk lines. alpd saves it by
     itself when a creation job fails.
  7. The UI client gives up on a request after 20 s (ui/live/api.js), so a
     hanging request can never stop the state polling.
  8. (2026-10-24, UX API gaps 1-3) New `POST password/check` and
     `POST reset` (below); `archive/cancel` answers `409
     archive.not_creating` when nothing is being created (as the mock).
     The image build runs `ui/stage-docs.sh`, so `docs/spec.md` is served
     as `ui/live/docs/spec.md` for the kiosk's specification page.
- 2026-10-20, second change (owner: Live is a portable backup station for
  most plug-and-play media, exFAT explicitly; lead):
  1. **Only the backup disk itself is checked.** The computer's own Windows
     being asleep, using Fast Startup or BitLocker no longer refuses an
     external disk: `ALP-STO-106` is not returned any more (the catalog
     entry stays). New codes for the disk's own state: `ALP-STO-108` the
     disk was not removed safely (exFAT VolumeDirty flag, NTFS dirty
     flag), `ALP-STO-109` Windows on this disk is asleep or used Fast
     Startup (its own `hiberfil.sys`). The same check runs before
     `archive/create`, `archive/recover` and opening at start-up.
  2. **exFAT archives are written in full.** Linux 6.12's exFAT cannot
     reserve space at once (no fallocate), so the archive file is filled
     with zeros (never sparse). This takes time: about the archive size
     divided by the disk's write speed (e.g. 500 GB at 150 MB/s ≈ 1 hour).
     The `archive.create` job stays in step `reserving` meanwhile; its
     `percent` moves from 20 to 58 and `message` shows the percent of the
     reservation ("Reserving 500 GB for the archive… 42%"). The UI should
     say that this can take a while and the disk must stay plugged in. An
     interrupted reservation continues where it stopped on the next try.
- 2026-10-20 (owner field test: no USB disk was accepted; lead):
  1. **Small margin instead of 20 GB.** The archive leaves only a safety
     margin free on the external disk: 1 GiB or 5 % of the free space,
     whichever is smaller. Smallest archive 1 GiB (about 1.1 GB free
     needed). `default_size_bytes` = `max_size_bytes` = most of the free
     space (free minus margin, whole MiB); the user can choose less.
  2. **Disks without partitions.** A filesystem written straight onto the
     device (e.g. a stick formatted as exFAT without a partition table) is
     a candidate too: `name` = `disk` (e.g. `sdb`), `partuuid` =
     `disk-<filesystem UUID>` (use it like a PARTUUID in `archive/create`).
     A disk with nothing on it is listed as `disk-<name>`, not usable.
  3. **Every external disk is listed with its reason.** New field
     `code` on each candidate: the catalog code (`errors/catalog.toml`)
     when `usable` is false, else `null`. `reason` is one plain sentence
     with the action, ready to show (no "ALPArchive cannot use this place:"
     prefix any more). Codes: `ALP-STO-100` not enough space (the numbers
     are in the sentence), `ALP-STO-101` FAT32, `ALP-STO-102` operating
     system (or its system partition), `ALP-STO-103` empty, unknown or
     unsupported format, `ALP-STO-104` write-protected, `ALP-STO-105`
     BitLocker, `ALP-STO-106` (no longer returned, see the second change),
     `ALP-STO-107` the disk could not be read. MBR extended-partition
     containers are not listed.
  4. Error bodies now carry `code` where one exists: `422 archive.refused`
     from `archive/create` has the same `code` and sentence as the
     candidate.
  5. Preparing (erasing) a disk: later, not in the alpha (owner).
- 2026-10-19, third change (owner decisions items 2, 6, 7, 8; lead):
  1. **Console sign-in (lock screen).** New `console` block in state
     (`state`: `open` | `locked`, `idle_lock_seconds`). New endpoints
     `POST live/console/signin`, `POST live/console/lock`,
     `POST live/console/activity`. A successful sign-in, `unlock` or
     `password/setup` answers with a session cookie (`alp_console`,
     HttpOnly, SameSite=Strict); the browser sends it by itself. While the
     console is locked every call except `state`, `console/signin`,
     `unlock`, `password/setup` (first start only) and `power/off` answers
     `401 console.locked`, and `GET state` hides names (see "Locked view").
     During first start (`lock.state = setup`) the console is open.
  2. **TPM auto-unlock.** `lock.tpm`: `none` (no chip) | `on` (the chip
     opens the index at start) | `off` (chip present, not used yet or it
     refused; the password opens the index and turns it on again).
  3. **Recovery key** (setup "Recovery page"): `POST live/recovery/create`
     makes a new recovery key for the archive and shows it once (key +
     QR). `archive.recovery`: `none` | `set`. `POST live/archive/recover`
     opens an archive from another (re-written) stick with its recovery key.
  4. **Delete with password:** `POST live/gallery/delete` and
     `POST live/gallery/trash/empty` ask for the password again.
  5. `phone/pair` also returns `certificate_url` (plain-HTTP page on the
     home network that installs the server's certificate on the phone) and
     `certificate_qr_svg`.
  6. Text fixed: candidates are external disks and USB sticks only.
- 2026-10-19, second change (owner storage decisions, ADR 0011):
  1. New `lock` block in state and two endpoints: `POST live/password/setup`
     (first start: choose the password) and `POST live/unlock` (every
     start). Until `lock.state` is `open`, archive, phone and chain calls
     answer `409 locked`.
  2. `archive/candidates` lists only external disks and USB sticks (never
     the computer's own disks, never a disk with an operating system on
     it). An empty list means "plug in the disk or USB stick you want to
     use"; the UI polls it every few seconds.
  3. Space: `archive.space` and a new `index` block (`size_bytes`,
     `free_bytes`, `space`: `ok` | `low` | `full`); `immich.state` can be
     `paused` (space full, uploads stopped).
  4. `hardware.checks[].code`: catalog code (e.g. `ALP-HW-103`) or `null`.
- 2026-10-19 (UX requests, additive only):
  1. `hardware.checks[].id`: stable id (`cpu`, `memory`, `uefi`,
     `secure_boot`, `tpm`, `storage`, `graphics`, `wired_network`; other
     checks: the item in snake_case).
  2. `phone.phones` (phones logged in) and `phone.last_upload` (when a
     photo a phone sent last arrived, since ADR 0077; until then `null`).
  3. `POST live/phone/pair` is now idempotent: the same login every call
     (until 2026-12-24, ADR 0073).
     New `POST live/phone/reset` makes a new password.
  4. New `POST live/archive/forget` for `archive.state = missing`.
  5. (Superseded by the second change: external disks and USB sticks only.)

Served by `alpd` on `http://127.0.0.1:8411` only (console listener,
`docs/contracts/api-access.md`). Same listener serves the UI: `GET /` answers
`302 Location: /live/`, and `GET /<path>` serves files from
`/usr/share/alp/ui/<path>` (source `ui/<path>`, so `ui/live/index.html` is
`/live/`). No directory listings; `index.html` for paths ending in `/`.

## Rules for every request

- JSON in and out, UTF-8. Every response has `Cache-Control: no-store`.
- `Host` must be `127.0.0.1:8411` or `localhost:8411`, else `421`.
- **POST** needs `Origin: http://127.0.0.1:8411` and
  `Content-Type: application/json` (a JSON body, `{}` when there is nothing
  to send), else `403 request.forbidden`. Body at most 64 KiB.
- UI pages get `Content-Security-Policy: default-src 'self'; img-src 'self'
  data:; style-src 'self' 'unsafe-inline'; object-src 'none'; base-uri 'none';
  frame-ancestors 'none'; frame-src http://127.0.0.1:2283` (the last part
  since 2026-10-26: the Immich gallery in an iframe). So: no inline `<script>`, nothing from the internet.
- Console lock: see "Console sign-in" below (third change; ADR 0009 #5 is
  superseded here by owner decision 8).
- Long jobs (Wi-Fi connect, archive create): the POST answers `202` at once
  with the job; progress is read by polling `GET /api/v1/live/state` (once a
  second is fine). One job per area at a time (`409 <area>.busy`).

### Error body (every 4xx/5xx)

```json
{ "error": { "key": "wifi.password_refused",
             "message": "The network answered, but signing in did not work…",
             "code": null } }
```

`key` is stable (UX may map it to its own wording). `message` is a plain
sentence ready to show. `code`: the catalog code (`errors/catalog.toml`)
where one exists (so far `archive.refused`: `ALP-STO-100`…`107`), else `null`.

### Job object

```json
{ "id": "archive.create", "state": "running", "step": "reserving",
  "message": "Reserving space: 3.2 GB of 7.4 GB at 4.1 MB/s, about 18 minutes left.",
  "percent": 36, "bytes_done": 3200000000, "bytes_total": 7400000000,
  "bytes_per_second": 4100000, "seconds_left": 1025, "seconds_running": 800,
  "seconds_since_progress": 0, "can_cancel": true, "error": null }
```

`state`: `running` | `cancelling` | `done` | `failed` | `cancelled`.
`percent`: 0–100 or `null` when unknown. The byte and time fields are
`null` when they do not apply (see the 2026-10-21 change). `error`: an error object (as above, without the outer `error` key)
when `failed`. A finished job stays in the state until the next job of that
area starts.

## Endpoints

### `GET /api/v1/live/state` → 200

```json
{
  "api": 1,
  "hardware": {
    "machine": "ASUSTeK COMPUTER INC. VivoBook K3402ZA",
    "verdict": "ok",
    "checks": [ { "id": "memory", "item": "Memory", "status": "ok", "value": "15.6 GB", "advice": "" } ],
    "report_file": "hw-ASUSTeK-...-20261019-0941.txt",
    "specs": { "cpu": { "model": "…", "threads": 8 }, "memory_bytes": 16777216000, "…": "see 2026-10-26 item 6" }
  },
  "network": {
    "online": true,
    "address": "192.168.1.23",
    "ports": [ { "name": "wlan0", "kind": "wifi", "state": "connected",
                 "address": "192.168.1.23", "ssid": "Home" } ],
    "wifi_present": true,
    "wpa3_off": false,
    "addresses": [ { "address": "192.168.1.23", "url": "https://192.168.1.23",
                     "port": "wlan0", "kind": "wifi" } ],
    "job": null
  },
  "lock": { "state": "open", "retry_after_seconds": 0, "tpm": "on" },
  "console": { "state": "open", "idle_lock_seconds": 300 },
  "index": { "size_bytes": 28000000000, "free_bytes": 27000000000, "space": "ok" },
  "archive": {
    "state": "open",
    "space": "ok",
    "place": { "partuuid": "…", "name": "sdb1", "label": "My Passport" },
    "size_bytes": 107374182400,
    "free_bytes": 106300000000,
    "job": null,
    "error": null,
    "recovery": "set",
    "serious": false
  },
  "immich": { "state": "ready", "error": null, "detail": null, "seconds_starting": null,
              "console_url": "http://127.0.0.1:2283/" },
  "power": { "state": "on", "job": null },
  "system": { "battery": { "percent": 87, "charging": true } },
  "phone": { "server_url": "https://192.168.1.23", "account": "family@alparchive.local",
             "paired": true, "phones": 1, "photos": 1284, "last_upload": null },
  "chain": { "state": "member", "chain_id": "3f9c2a1be04d7781", "role": "created",
             "since": "2026-10-19T09:41:00Z" }
}
```

- `hardware.verdict` / `checks[].status`: `ok` | `note` | `fail`.
  `report_file`: name on the stick's `ALP-REPORT` drive, or `null` (not saved).
  Since alpha 0.2.2 (T28) the check runs in the background after alpd
  starts: until it is done `hardware` is `{"machine": "", "verdict":
  "note", "checks": [], "report_file": null, "specs": null, "pending":
  true}` (usually for well under a second); `pending` is absent after.
- `network.online`: some port has a home-network address; `address` is the
  one shown to the user (phones use it). `ports[].kind`: `wired` | `wifi`;
  `state`: `connected` | `waiting` (cable in / Wi-Fi joined, no address yet) |
  `off`. `ssid` only for Wi-Fi. `job`: the Wi-Fi connect job or `null`.
- `lock` is about the encrypted index on the stick: `state`: `setup`
  (first start: no password chosen yet) | `locked` (the index is closed:
  no TPM chip, or the chip did not open it; the unlock screen asks for the
  password) | `open`. `retry_after_seconds` > 0 after several wrong
  passwords (shared by unlock, sign-in and delete). `tpm`: `none` | `on` |
  `off` | `disabled` (see change list; `disabled`: serious encryption,
  the password is typed at every start).
- `console` is about the screen: `state`: `open` | `locked` (lock screen:
  sign in with the admin password). `idle_lock_seconds`: the screen locks
  by itself after this many seconds without `console/activity` or another
  call that needs the console open (`GET state` does not count). Not
  while setup is unfinished (`setup.complete` false): the idle lock starts
  once the setup screens are done or left (owner decision 2026-11-23); a
  restart still ends the session.
- `archive.recovery`: `none` (no recovery code made yet) | `set`; `none`
  unless `open`. `archive.serious`: `true` when the archive was made with
  serious encryption (recovery needs the code and the passphrase).
- `index`: the encrypted index on the stick (database, thumbnails, keys);
  zeros until open. `space` (also `archive.space`): `ok`, `low` (below
  10 %), `full` (reserve reached: uploads are paused).
- `archive.state`: `locked` (password not typed yet) | `none` (not set up with this stick) | `creating` (see
  `job`) | `opening` (the archive's unit is opening it after the sign-in; no `error`; `missing_disks` as in `missing`; at most 3 minutes, then `missing` with the error that it did not open in time; 0.2.93) | `open` |
  `missing` (set up, but the disk or file is not found; see `error`) | `failed` (see `error`). `place`, sizes:
  `null`/0 unless `open`. With a pool, an open archive's `place` is `{partuuid: null, name: "", label: "<every
  member disk's name, joined with and>"}`; `archive.disks` lists each pool disk's screen name in every state
  (empty without a pool; masked on the lock screen as `place` is). Additive (owner report 0.2.93).
- `immich.state`: `off` (archive not open) | `starting` | `ready` |
  `paused` (no room left; see `error`) | `failed`.
- `phone`: `server_url` and `account` are `null` until the first pairing;
  `paired` = a phone is logged in to the family account; `phones` = how
  many; `photos` = photos and videos kept (`null` while the photo
  service cannot say, never 0 for that); `last_upload`: when a photo a phone
  sent last arrived, RFC 3339, or `null` when none is noted.
- `hardware.checks[].id` is stable; `item`, `value`, `advice` are English
  text for display.
- `chain.state`: `none` | `member`; `role`: `created` | `joined`;
  `chain_id`: 16 hex characters, safe to show (it does not reveal the words).

### `POST /api/v1/live/password/setup` → 200 `{}`

First start only. Body `{ "password": "…" }` (8–128 characters, no
control characters; the UI asks twice and compares). Makes room on the
stick, locks the index with this password, opens it, and sets the same
password for the maintenance login (tty2). Takes up to about 30 seconds.
Answers with the console session cookie (the console stays open).
Errors: `400 password.too_short`, `400 password.invalid`,
`409 index.exists` (already chosen), `409 state.not_ready` (the stick's
storage is missing), `500 index.failed`.

### `POST /api/v1/live/unlock` → 200 `{}`

Body `{ "password": "…" }`. Opens the index, then the archive (if set up),
then Immich starts. Also signs in the console (cookie), so the password is
typed once. With a TPM chip it turns auto-unlock on again (`lock.tpm` =
`on`) for the next start. When the index is already open (the chip opened
it) the password is checked and the console signed in, nothing else. Errors: `403 password.wrong`, `429 password.wait`
(too many tries; `retry_after_seconds` in the error object),
`404 index.missing` (the stick's index was not found), `500 index.failed`.
After 5 wrong passwords each try waits 30 s, doubling up to 1 hour.

### `GET /api/v1/live/wifi/networks` → 200

Scans; takes up to about 6 seconds.

```json
{ "networks": [ { "ssid": "Home", "security": "psk", "signal": 4, "connected": false } ] }
```

Strongest first. `security`: `open` | `psk` | `8021x` | `wep`. `signal` 0–4.
Errors: `409 wifi.no_device`.

### `POST /api/v1/live/wifi/connect` → 202 `{ "job": Job }`

Body `{ "ssid": "Home", "password": "…" }` (`password` omitted or `""` for
open networks). The password is stored on the stick for the next start
(owner decision) and never logged. Job steps: `joining`, `address`; `done`
when the port has an address (up to about 60 s).
Errors: `400 wifi.password_length` (8–63 characters), `400 wifi.enterprise`
(work or school login), `400 wifi.wep`, `404 wifi.not_found`,
`409 wifi.no_device`, `409 wifi.busy`. Failed job keys:
`wifi.password_refused`, `wifi.not_found`, `wifi.no_answer`, `wifi.no_address`, `wifi.failed`.

### `GET /api/v1/live/archive/candidates` → 200

Looks at external disks and USB sticks plugged in (read-only; takes a
few seconds). The computer's own disks and the ALP-OS stick are never
listed. Every partition of every external disk is listed (a disk without
partitions as one entry), usable or not; one that is not usable has
`usable: false`, a `reason` and a `code`.

```json
{ "candidates": [ {
    "partuuid": "…", "name": "sdb1", "label": "My Passport", "fs": "ntfs",
    "disk": "sdb", "disk_model": "WD My Passport", "size_bytes": 999000000000,
    "free_bytes": 812000000000, "usable": true, "reason": null, "code": null,
    "recommended": true, "default_size_bytes": 810925686784,
    "min_size_bytes": 1073741824, "max_size_bytes": 810925686784,
    "has_archive": false },
  { "partuuid": "…", "name": "sdc1", "label": "STICK", "fs": "vfat",
    "disk": "sdc", "disk_model": "SanDisk Ultra", "size_bytes": 32000000000,
    "free_bytes": 0, "usable": false, "code": "ALP-STO-101",
    "reason": "FAT32 can't hold the archive. Use a disk formatted as exFAT, NTFS or ext4, or another disk.",
    "recommended": false, "default_size_bytes": 0, "min_size_bytes": 1073741824,
    "max_size_bytes": 0, "has_archive": false } ] }
```

Usable ones first, the recommended one (most free space) first of all.
`reason`: plain sentence with the action when `usable` is false; `code`:
its catalog code (list in the 2026-10-20 change). Sizes: the archive
keeps a margin of 1 GiB or 5 % of the free space (the smaller) free;
`default_size_bytes` = the smaller of `max_size_bytes` and 16 GB (exFAT, NTFS) or 64 GB (ext4). `free_bytes`, `default_size_bytes`
and `max_size_bytes` are 0 when `usable` is false.
`has_archive`: an `ALPArchive` folder is there (`usable` is false): it can
be opened with its recovery key (`archive/recover`).

### `POST /api/v1/live/archive/create` → 202 `{ "job": Job }`

Body `{ "partuuid": "…", "size_bytes": 107374182400 }`. Job steps and
percent: `preparing` 5, `reserving` 20, `encrypting` 60, `formatting` 80,
`done` 100. Then Immich starts by itself (`immich.state`).
Errors: `409 locked`, `404 archive.not_found`, `400 archive.size` (outside min–max),
`409 archive.exists` (this stick already has an archive),
`409 archive.busy`, `422 archive.refused` (message says why and `code`
is the catalog code, as in `archive/candidates`). Failed job keys:
`archive.failed`, with `code` `ALP-STO-110`…`114` by step (2026-10-21).

### `GET /api/v1/live/disks` → 200 `{ "disks": [Disk] }` (feature `disks`, T58)

Every disk, including the ALPArchive stick and the computer's own disks, classed by ADR 0022. Behind the console sign-in gate.

```json
{"id": "sdb-12", "name": "sdb", "model": "SanDisk Extreme", "size_bytes": 1000204886016,
 "kind": "stick" | "external" | "internal", "role": "system" | "backup" | "other",
 "locked": true, "lock": "stick" | "internal_live" | "backup" | "write_protected" | "open" | null,
 "safe_to_remove": false, "health": "healthy" | "wear" | "failing" | null, "temperature_c": 38,
 "parts": [{"partuuid": "...", "name": "sdb1", "label": "...", "fs": "exfat", "size_bytes": 0}]}
```

- `id` is the disk id the other disk routes take (`<name>-<diskseq>`).
- `model` and `label` are made safe for the screen, but are still text from the device: show them as text only.
- No serial numbers or WWNs are shown.
- `health` and `temperature_c` come from SMART (read at most once a minute per disk; a disk asleep is not woken). Either is null when unknown.
- **In Live, every internal disk is `locked`, with `lock: "internal_live"`.** Its partitions are listed only so the person can recognise it. Nothing on it is mounted or read.
- **Every disk route refuses the stick and internal disks with `403 disk.locked` (ALP-STO-124),** whatever id the screen sends: `disks/prepare`, `disks/format/estimate`, `disks/format` and `archive/create`. Files and Import refuse them too: they list only external disks.

### `GET /api/v1/live/events` → 200 `{ "events": [Event] }` (feature `events`, T58)

What alpd did to disks, oldest first: the last 200 events since alpd started. `recovery.replace` `done` is told
for 14 days, also after a restart (only its date is kept, `live/words-replaced`), and not longer. Behind the console sign-in gate.

`Event = {"at": 1793900000, "kind": "disk.format", "disk": "SanDisk Extreme", "size_bytes": 0, "mode": "quick" | "secure" | null, "fs": "exfat" | "ext4" | null, "result": "started" | "done" | "failed" | "stopped", "code": "ALP-STO-122" | null}`

- **A fixed form.** No passwords, tokens, file names or labels.
- **The list lives in alpd's memory.** A local process cannot add to it: a journal line tagged like ours never reaches it (review R5).
- **The journal also gets each event**, as an `ALP-EVENT …` line from alpd.service.

### `POST /api/v1/live/log/save` → 200 `{ "file": "ALP-OS log 2026-12-22.txt" }` (feature `log_save`)

Body `{"media": "<id from state.media>", "messages": [{"time": 1793900000, "category": "network" | "system" | "alerts" | "access", "level": "info" | "warn" | "bad", "text": "<key of en.json>" | null, "key": "<error key>" | null, "code": "ALP-STO-122" | null}]}` (at most 400). Writes the screen's messages as a text file into the root of the disk (exFAT, FAT32 or NTFS), never over a file that is there, and lets go of the disk again.

A password can never be in this file (owner, 2026-12-22), so there is no free text in the request that could reach it. alpd writes only names it knows, with the words compiled into it: the text of `en.json` with "…" for every `{…}`, the error key when it is one of alpd's, the code and its title when it is in the catalog, and the time when it is a likely one. Everything else is dropped (`alp_live::logsave`). `409 media.busy`, `409 export.busy`, `422 export.disk`, `500 log.save`.

### `POST /api/v1/live/report/save` → 200 `{ "file": "ALP-OS report 2026-12-27.txt" }`

Body `{}`: the log of this start and the diagnosis go to the ALP-REPORT partition. Body `{"media": "<id from state.media>"}`: both go as one text file into the root of that disk, under the same rules as `log/save`. It names Wi-Fi networks and disks, never a password.

### `POST /api/v1/live/file-manager/start` → 200 `{}` (feature `file_manager`, ADR 0085)

Body `{"change": ["<id from file-manager/list>", …], "password": "…"}`; without `change` everything opens look-only and no password is needed. All of the disks open for changes, or nothing opens: the error's `index` (from 1) says which one of the list was in the way. `404 fileman.gone`, `422 fileman.change`, `422 fileman.windows`, `409 fileman.running`, `409 fileman.no_password`.

`GET /api/v1/live/file-manager/state` → `{"file_manager": {"state": "off" | "running" | "closing", "ended": "written" | "saved" | "unwritten" | "pulled" | null, "stuck": "unplug" | "restart" | null}}` (`stuck`: while closing, neither the program nor a disk did anything for three minutes; `saved`: only disks inside the computer were changed): the same as in `state`, but quick. This and `file-manager/list` do not count as use of the console.

### `POST /api/v1/live/disks/eject` → 200 `{}` (feature `disk_eject`, T58)

Body `{"disk_id": "sdb-12"}`.
- **What it does:** syncs and switches off an external disk that is not open (its SCSI device is deleted), so it can be pulled out. It then drops out of `live/disks`.
- **No password:** nothing on the disk is changed.
- **Errors:**
  - `403 disk.locked` (the stick or an internal disk);
  - `404 disk.not_found`;
  - `409 disk.open` (close it in Files first, or a disk of the open archive: shut down first);
  - `409 archive.busy`;
  - `500 disk.eject_failed`.
- **Event:** `disk.eject done`.

### `POST /api/v1/live/disks/rename` → 200 `{}` (feature `disk_rename`)

Body `{"disk_id": "sdb-12", "partuuids": ["…"], "partuuid": "…", "name": "Holiday", "password": "…"}`: `partuuids` is every
partition the person saw, `partuuid` the one to rename.
- **What it does:** writes the name (label) of one partition of an external disk, in the sandbox of `disks/check` with only that
  partition writable: `exfatlabel`, `fatlabel`, `e2label` or `ntfslabel`. No file on the disk is touched.
- **The name:** letters A to Z, digits, space, `-` and `_`; at most 11 on exFAT and FAT32, 16 on ext4, 32 on NTFS. It is in no
  log and no event.
- **Never:** the archive's disk, the stick, a disk inside the computer, an open or changed disk (the checks of `disks/format`).
- **Errors:** `403 password.wrong`, `403 disk.locked`, `404 disk.not_found`, `409 archive.busy`, `disk.changed`, `disk.refused`,
  `422 disk.rename_name`, `422 disk.rename_kind`, `500 disk.rename_failed`.
- **Event:** `disk.rename done` or `failed`.

### `POST /api/v1/live/disks/check` → 202 `{ "job": Job }` (feature `disk_check`, T58)

Body `{"disk_id": "sdb-12"}`.
- **What it does:** runs the job `disk.check`. For every disk it reads the health the disk reports itself (SMART; a disk that sleeps is not woken). Every disk that is not in use, also one inside the computer, but never the one ALP-OS runs from, also gets a read-only check of every partition: `fsck.exfat -n`, `e2fsck -n -f` or `ntfsfix -n`. Other kinds are reported as "cannot be checked here".
- **The sandbox (review R8).** Each check runs in a `systemd-run` sandbox with:
  - no network;
  - only that partition, read-only (`DevicePolicy=closed`, `DeviceAllow=<dev> r`);
  - no capabilities;
  - memory, task and time limits.
- **Output.** The fsck output is never logged or shown. The done job's `message` gives the result in words, one line each: first "Disk health: good.", then each partition, e.g. "Photos (EXFAT): no problems found.", or that the files were not checked and why (in use, ALP-OS runs from it, Windows asleep, BitLocker, not shut down cleanly). A problem is reported as "problems found. Nothing was changed; …".
- **Stopping:** it can be stopped with `archive/cancel`.
- **Errors:**
  - `404 disk.not_found`;
  - `409 archive.busy`;
  - a failed job has code `ALP-STO-125`.
- **Events:** `disk.check started`, then `done`, `failed` or `stopped`.

### `POST /api/v1/live/disks/prepare` → 202 `{ "job": Job }`

(2026-10-24, third change.) "Prepare this disk": erases a whole external
disk and formats it as exFAT (label `ALPArchive`, one partition; MBR, GPT
above 2 TiB). Body `{ "disk_id": "sdb-17", "partuuids": ["…", …],
"password": "…" }`: `disk_id` and the `partuuid` of every candidate of that
disk exactly as the UI listed them (the warning screen shows them all:
label, format, size). Only when that disk's candidates have
`can_prepare: true`. Needs a signed-in console and the admin password
(same back-off). The UI shows a warning that lists what will be erased and
uses slide-to-confirm before calling it. Job id `disk.prepare`, steps
`checking` 5, `erasing` 30, `formatting` 60, `done` 100 (about a minute;
cannot be cancelled). Afterwards the disk is listed again as a usable
exFAT candidate (`archive/candidates`).
Errors: `403 password.wrong`, `429 password.wait`, `409 archive.busy`
(a job runs), `409 archive.exists` (this stick already has an archive),
`404 disk.not_found` (unplugged, or another disk now has this name),
`409 disk.changed` (the partitions differ from the list: look again),
`422 disk.refused` (`code` `ALP-STO-120`, message says why). Failed job
key: `disk.failed`, code `ALP-STO-119`.

### `POST /api/v1/live/disks/format/estimate` → 200

(2026-11-03, T49, Advanced > Disks; changed 2026-12-28, ADR 0097: there is
no secure format any more.) What a format of one external disk does, as
plugged in now. Body `{ "disk_id": "sdb-17", "partuuids": ["…", …] }` (as
for `disks/prepare`). Needs a signed-in console; no password (nothing is
written). Answer:
`{ "size_bytes": 32000000000, "quick": { "text": "…", "seconds": 60 } }`.
Show the `text` as it is (it must not promise more: old files can often be
brought back).
`warnings` (list, may be empty) names what is on the disk; the last
screen before the slide must say each one: `bitlocker` (BitLocker data,
lost for good), `windows` (Windows or another system's partitions, also a
Windows dynamic disk: the disk may start a computer), `alparchive_folder`
(an ALPArchive folder, e.g. another stick's archive). Formatting is still
allowed (external disk, review G3).
Errors: `404 disk.not_found`, `409 disk.changed`, `409 archive.busy`,
`422 disk.refused` (`code` `ALP-STO-123`), `403 disk.locked` (`ALP-STO-124`).

**Added 2026-11-08 (T58):**
- **`confirm`:** a one-time confirmation (32 hex characters, review R4). `disks/format` must send it back.
  - It is bound to what this estimate saw: the disk id with its diskseq, the size, the PARTUUIDs, and the file system of a disk without partitions.
  - It is good for 5 minutes and works once; any attempt uses it up, right or wrong.
  - A newer estimate replaces it. Locking the console or a new sign-in drops it.
  - It protects against races (the disk changed between the screens), not against access: the password does that.
- **`bytes_used`:** bytes in use on the partitions that could be looked at read-only, or null.
- **`files`:** null for now.
- **New warning `system`:** a Linux root, /usr or swap partition, or another installed operating system. The disk may start a computer.

### A second disk for the archive (0.3, ADR 0058)

- `GET archive/disk/add` → `{"can", "why": Fail | null, "words", "passphrase", "needed_bytes", "used_bytes", "room_bytes", "first", "disks": [...]}`. `disks` as in `install/disks`, with only `offers.full_archive`, and `disk_id` and `partuuids` for the calls below.
- `POST archive/disk/add/check {"disk_id", "partuuids"}` → `{"confirm", "size_bytes", "room_bytes", "room_after_bytes", "erases", "warnings"}`. `confirm` works as in `disks/format/estimate`.
- `POST archive/disk/add {"disk_id", "partuuids", "confirm", "password", "erase", "os_erase", "words", "passphrase"}` → 202, job `disk.add` (about a minute; the archive stays open). `erase: true` is needed when something is on the disk (else `disk_add.erase`), `words` when the archive has recovery words (else `disk_add.words_needed`; wrong ones end the job with `recovery.wrong`, before the disk is touched).
- `POST archive/disk/add/retry` → 200: try again now.
- `POST archive/disk/add/leave {"password"}` → 202, job `disk.leave`: back to one disk; nothing is erased.

**Replacing a broken disk (ADR 0068)** goes through the same calls, in the same order.

- `replaces` (`GET`, `check`, and `state.archive.replaces`): the name of the broken disk a new one takes the place of; `null`: the new disk is a second one. `state.archive.adding.replaces` says the same while it runs, and only then.
- Sizes, for the two warnings: `room_bytes` (the archive's largest size now), `used_bytes`, and `room_after_bytes`, in `GET` for each disk and in `check` for the chosen one. Warn when `room_after_bytes < room_bytes`. Both also when a second disk is added.
- `why` (`GET`) and 409 answers, new: `disk_add.connected_again` (restart, nothing to replace), `disk_add.older_copy` (the disk that is left misses the newest photos), `disk_add.copy_unknown` (that cannot be told).
- The job `disk.add` can end with `disk_add.joins_later`: the new disk is chosen and ready, the archive could not be opened with it; a restart goes on. During the job the archive is closed for up to a minute.
- `disk_add.behind` (409 of `leave`, and an alert): the first disk dropped out for a while, so the newest photos are only on the new one. `leave` works again when they were copied back. The job `disk.leave` can end with it too, when that happens while the archive closes; both disks then stay. `adding.state` is `repairing` until then.
- `confirm` is void when another disk broke meanwhile (`format.confirm_stale`).
- While it runs `adding.can_leave` is false. `state.archive.replaces` is not `null` when the new disk is away or fails (`trouble`, `new_disk`): then another one can be chosen, with the same calls.

**Going on with one hard disk (ADR 0068, second addendum)**

- `state.archive.replaces_part`: the partition of the broken disk `replaces` names; `null` when nothing can be replaced.
- `POST archive/disk/alone {"password", "lost"}` → 202, job `disk.alone`: the archive goes on without the disk `lost` (the value of `replaces_part`), for good. Nothing is erased. The archive is closed for up to a minute.
- 409: as for a replacement, and `disk_add.disks_changed` when `lost` is not the broken disk any more. The job can end with `disk_add.alone_failed` (nothing changed), `disk_add.behind` (after a replacement that failed: the newest photos are only on the new disk, so the replacement stays) or `disk_add.one_later` (chosen, but the archive did not open; a restart goes on). The job `disk.leave` can end with `disk_add.one_later` too.
- `state.archive.adding.lose` (ADR 0068, third addendum): the partition of the new disk when it is gone and the newest photos are, or may be, only on it; else `null`. `POST archive/disk/alone {"password", "lost": <that>, "accept_loss": true}` goes on without it: those photos are lost for good, so warn first. 409 `disk_add.disks_changed` when the disk is back or another one is gone. The job ends with `disk_add.alone_failed` when the first disk does not open writable; all is as before then.
- Afterwards `state.archive.adding.state` is `alone` until it is a normal archive on one disk (`why`: `closed`, `no_room`, `damaged`, `other`, or `null`; `can_leave` false; `disk` is the lost one). Until then adding a disk is refused with `disk_add.alone`. Alerts: `disk_add.alone_no_room`, `disk_add.alone_damaged`, `disk_add.alone_stopped`.

### `POST /api/v1/live/disks/format` → 202 `{ "job": Job }`

(2026-11-03, T49; since 2026-12-28 always the quick way.) Formats a whole external
disk that is **not the archive's disk**: a new partition table and one
exFAT partition (MBR, GPT above 2 TiB). Body
`{ "disk_id": "sdb-17", "partuuids": ["…", …], "mode": "quick",
"label": "Photos", "password": "…" }`. `label` is optional (default `USB`;
1–11 of A–Z a–z 0–9 space `-` `_`). Needs a signed-in console and the admin
password (same back-off). The UI shows the warning listing what will be
erased, the text, and slide-to-confirm with the disk name
on the last screen. The server checks again, here and in the job: external
(USB) only; never the stick, the computer's own disks or the archive's disk
(by `disk_id` and PARTUUID); not write-protected; nothing of it mounted
(Import or Files must eject it first); partitions exactly as listed.
Job id `disk.format`: `checking` 2, `formatting` 88–92, `done` 100
(seconds; it cannot be cancelled). Any other `mode` is `400 request.json`.
Errors: `400 request.json` (mode, label), `403 password.wrong`,
`429 password.wait`, `409 archive.busy`, `404 disk.not_found`,
`409 disk.changed`, `422 disk.refused` (`code` `ALP-STO-123`). Failed job
key: `disk.format_failed`, code `ALP-STO-122`.

**Added 2026-11-08 (T58):**
- **Body:** also `"confirm"` (from the estimate, required) and `"fs": "exfat" | "ext4"` (optional, default exfat).
- **ext4:** a Linux partition type, `mkfs.ext4 -m 0`, and a label of up to 16 characters (exFAT stays at 11).
- **New errors:**
  - `409 format.confirm_stale` (no confirmation, a used or old one, or the disk changed): go back to the estimate.
  - `403 disk.locked` (`ALP-STO-124`): the stick or an internal disk.
- **The job checks again, right before each write, that the disk is the same and still external** (review R2).
- **Events:** every format writes events to `GET live/events`: `started`, then `done`, `failed` (with its code) or `stopped`. While it runs the disk is
writable through its own allowance (`/run/alp/allowed-format`), so an open
archive is not touched; afterwards every partition and the disk are
read-only again.

### Files, read only (stage F, feature `media_files`, 2026-11-04)

External disks for Settings > Advanced > Files (crates/alp-core/src/live_media.rs on
crates/alp-live/src/media.rs). All need a signed-in console. A disk is named only by
its opaque `id` from `state.media`; a path is a JSON list of names the server listed
(each one name: never empty, `.`, `..`, or containing `/`). Every call checks the
disk's role again (only external disks, never the stick, the computer's disks or
the archive's disk; allowed file systems only).

- `state.media` (signed in only; `[]` otherwise): `[{id, kind, label, fs_type, size_bytes,
  mounted, refused}]`; `kind` is `ssd`, `hdd`, `stick` or `card`; `refused` is the reason as text, or `null`. Refreshed at most
  every 5 s, and at once after open and eject.
- `state.cable` (signed in only; `[]` otherwise, and as long as the image has no unit for phones; ADR 0112): `[{id, name, kind, whose}]`, the phones plugged in; `kind` is `phone` or
  `iphone`, `whose` the name its photos went under the last time, or `null`. Its `id` goes where a disk's does in `media/open`,
  `media/list`, `media/file`, `media/eject` and `media/import/*`, never to an export. Until its owner allows it on the phone, `media/open`
  and `media/import/look` answer `409 import.phone_waits`: ask again.
- `POST media/open {media}` → 200 `{free_bytes}` (`null`: not known): mounted read-only (`ro,nosuid,nodev,noexec,
  nosymfollow`, the partition read-only in the kernel).
- `POST media/list {media, path, offset}` → 200 `{entries: [{name, dir, size_bytes}],
  truncated, skipped}`; at most 500 entries per page; links and special files are
  never listed. Only on an open disk (`409 media.not_open`).
- `POST media/import/look {media, folders?}` (feature `archive_import`, ADR 0051) → 202 `{}`:
  look for photos and videos on an open or closed disk, all of it or in `folders` (each a list of
  names). `POST media/import/start {folders?}` → 202: copy what was found, all of it or only the
  numbers `folders` of `state.import.folders`, or the files `picked` (below); `whose`: of a phone, the name its photos stand
  under in Files (`400 files.device_name` when it cannot be used; left out for the Secret folder). `POST media/import/stop` → 200:
  stop after the file being copied; a later look and start go on from there. `409 import.busy`,
  `409 import.nothing` (no look before), `409 archive.busy`, `409 archive.not_open`.
- `state.import` (signed-in console only): `secret` (it goes into the Secret folder), `phase` `none`, `looking`, `found`, `running`, `done` or
  `stopped`; `media`, `label`, `phone` (it is a phone); `found {photos, videos, beside, bytes, known, unread}` (`known`: imported from
  this disk before); `files`, `all_files`, `bytes`, `all_bytes`, `photos`, `videos`, `same` (in the
  archive already), `failed` (not readable), `seconds_left`; `now {name, key}`: the file that is copied now, with
  its key for `media/file` (never for the Secret folder); `folders [{name, others, photos, videos, beside, bytes}]` (at most 200;
  `name`: up to two names from the top, none for files in the root; `others`: all that found no place);
  `into {first, count}`: where the new files are on the Files page; `error {key, message}`:
  `import.stopped`, `import.unplugged`, `import.full`, `import.dates` (the metadata program does not work), `import.failed`.
- Secret folder (0.3, ADR 0057), all for the signed-in console on the screen's own socket:
  - `state.secret` (else `null`): `phase` `none`, `locked`, `creating`, `opening`, `open`, `closing` (nobody can look, a copy is not
    finished), `still_open` (could not be unmounted, tried again), `deleting`; `min_password`, `closes_in` (seconds). Only while `open`: `move {phase, files, all_files, bytes, all_bytes, failed,
    seconds_left, returned, error}`; `returned`: moved photos the gallery has again. While it is not open, `state.import` and
    `state.export` of the folder keep numbers only.
  - Over TCP these are `404 request.not_found`, and `state.secret` is `null`.
  - `state.secret.damaged` (while `locked`): it cannot be opened with any password; it stays as it is. `state.secret.look_only` (while
    `open`): `null`, `disk` (one of the archive's disks is missing) or `key` (its key file is not as ALP-OS wrote it): only looking and
    `secret/out`; everything that changes it is `409 secret.look_only`.
  - `409 secret.maintenance`: not while the maintenance terminal runs.
  - `POST secret/create {password}`: the folder's own new password, the only way in (`422 secret.password_short`,
    `secret.password_letters`, `secret.password_same`: it is the ALP-OS Password). `409 secret.exists`. After 60 s
    `503 secret.slow`: the disk is busy, it goes on by itself. `state.secret.seconds`: how long the step runs already;
    `state.secret.failed` (while `none` or `locked`): the key of why a creation came to nothing, or `secret.made_locked` (also the
    answer, 500): the folder is there, but its first opening did not work; its password opens it. `state.secret.part` of `parts`:
    how far making it came. In a late answer (`stale_seconds`) `state.secret` is looked up anew, or `null`: not known now.
  - `POST secret/unlock {password}`: `403 password.wrong` (counted by itself, also over a restart). `POST secret/password {password, new}`:
    another password. `POST secret/lock {stop}`: `stop: true` ends copies into and out of it too.
  - `POST secret/list`, `secret/chosen`, `secret/ids`, `GET secret/view?at=…`: as `files/list`, `files/chosen`, `files/ids`, `files/view`.
    `POST secret/out {media, picked}` or `{media, key}`: as `files/export/start`. `POST secret/remove {at}`: delete one file for good. `403 secret.locked` when it is not open for
    this session.
  - `POST secret/move {key}` or `{picked}` (never without any) → 202: move files of the archive into it.
    `POST secret/move/find`, asked the same: `{files, bytes}`, with what belongs to them. `POST secret/move/stop`, `POST secret/move/go-on`, `POST secret/returned/delete`.
  - `POST secret/delete/confirm {password}` with the ALP-OS Password, not the folder's → `{confirm}`, for one
    `POST secret/delete {confirm}`.
  - `POST media/import/look {…, into: "secret"}`: look for what the open folder lacks; the start after it copies into it.
- **The finder (feature `archive_files`, demo 0.70 Files; ADR 0110).** One way to ask for files, for the archive, its
  recycle bin, the Secret folder (`secret/…`) and a disk to import from (`media/import/…`).
  `POST files/list {place, path, view, search, smart, everywhere, kind, device, year, format, tag, pictures, way, day, month, sort, back, picked}` → 200
  `{list, from, files, shown, folders, all_folders, total {files, bytes, kinds}, days, shapes, menus {kinds, devices, formats, tags, years}, smart, reading}`.
  - `place`: `all`, `favourites`, `archive`, `bin`, `best` (photos that suit a background, while smart search is on: what it finds of
    landscapes, animals and things, without people), `kind:<kind>`, `device:<name>` or `tag:<name>`. What is in the Archive keeps its
    place in the others. `path`: folders as the page shows them: device, source program, year, month (`12 December`), day (`2026-12-10`); files without a day
    stand in `No date`. The `bin` has no folders: one list, by the day a file went there. With a `search` (or `everywhere: true`) the files come from all folders below. `smart: true`: also what smart search
    finds for the words, when `smart` of the answer says it is on.
  - `view`: `folders` (the folders of this path, then its files) or `gallery` (all pictures below it, newest first). `sort`: `name`, `date`,
    `kind`, `size`; `back: true`: the other way round. `kind`: `photo`, `video`, `document`, `other`. `way`: `wide` or `tall` pictures. `day`: `2026-12-10` or `none`; `month`: `2026-12`.
  - `files`: one page (200) `{id, name, kind, size_bytes, day, device, folder, tags, favourite, archived, days_left, copy, key, small, usual, on}`.
    `id`: 16 hex digits. `on`: chosen by `picked`. `small`: the photo whose small picture shows this file. The next pages:
    `{list, from, picked}`; `409 files.changed`: the list is another by now, ask for it anew.
  - `days` `[[day, pictures]]` and `shapes` (one letter for each picture: its width to its height, `alp_live::filelist::shape`) are in the order of the list, for `gallery`
    only: the screen knows the height of everything before it has a file. `menus`: what the filters can offer here.
  - `reading`: the gallery is read for the first time and the list still grows (photos so far).
- **A choice** is a list of steps, the last one about a file decides: `picked: [["+", {filter}], ["-", "<id>"], …]`. A filter is what the
  list takes. At most 3000 single files and 200 filters (`422 files.too_many`). An id that is on no list is no file.
  `POST files/chosen {picked, place, list, lines}` → `{files, bytes, kinds, favourites, archived, copies, these, folders, days, lines, more_lines}`: how much is chosen, of each
  folder and day of `list` too; with `lines: true` also as lines a person can read (`{folder, files, bytes, file}`).
  `POST files/ids {place, list, from, to}` → `{ids}`: the files between two clicks.
- `GET files/places` → 200 `{devices [{name, kind, files, photos}], tags, phones, best}`: the side menu (`best`: there is such a place). `kind`: `phone`, `camera`, `action`, `computer`,
  `other`. `phones`: where photos can be moved to.
- `POST files/favourite {picked, on}`, `POST files/archive {picked, on}`, `POST files/tags/rename {tag, name}` → 200: what is said about
  files. `POST files/rename {id, name}` → `{name}`: another name on the screen and in an export, never on the disk; the ending stays.
- `POST files/folder {place, path, name}` → `{name}`: a folder of the person's own in the open one (`all` or `device:<name>` and the path
  below it), under the name or the first free one after it (`New folder 2`). `POST files/paste {picked, place, path}` → `{files}`: these files
  stand in the open folder as well (ADR 0111); `files`: how many are new there. They take no more room. `files/list` shows such a file
  a second time, with an `id` of its own and `copy: true`, and counts it once (`copies` of `files/chosen`: how many are chosen only there); `folders` have `own: true` for a folder the person made.
  `files.too_many_copies`, `files.too_many_folders`, `files.gone`, `files.gone_copied`.
- `POST files/trash {picked}` → `{files, taken_out, undo}`: into the recycle bin, for 120 days. A file that is chosen only where it was
  pasted leaves that folder and stays where it is (`taken_out`); a folder of the person's own goes when it is chosen as a whole. `POST files/restore {picked}` (of the bin) or
  `{undo}` → `{files}`. `POST files/delete {picked, these, password}` (of the bin) → `{files, failed}`: for good, with the ALP-OS Password. `these` is the word that `files/chosen {picked, place: "bin", now: true}` gave for exactly these files when the person was asked; when the bin holds others by now: `files.bin_changed`, and nothing is deleted. While an import or a move works: `archive.busy`, before anything is deleted.
  Not while the archive is at risk (`409 archive.critical`) or files move into the Secret folder (`409 secret.move_busy`).
- `POST files/place {picked, device, folder}`, `POST files/tag {picked, tag}` → 200 `{files, undo}`: where gallery
  photos stand on the page, and a tag on them. Only the page changes, never a photo. `POST files/undo {undo}` takes
  the last of these back; `files.no_undo` when it no longer can.
- `GET files/play?gallery=<id>` or `?at=<JSON list>` with `Range: bytes=…` → 206: one part (at most 4 MiB) of a
  video (`mp4`, `m4v`, `mov`, `webm`) for the large preview; without `Range` only a video up to 4 MiB (else 416).
  Read only, never read whole into memory; the gallery's video from the photo service's store.
- `GET files/info?gallery=<id>` or `?at=<JSON list>` → 200 `{width, height, seconds, camera, f_number, exposure,
  iso, city, state, country}` as the photo service read them, any of them null, or `{}`.
- `GET files/view?gallery=<id>` or `?at=<JSON list, URL-encoded>` → a picture of a photo or video
  (`image/jpeg`, `image/png`, `image/webp`), or the first 256 KiB of a text file. `422 media.type`: nothing to show.
- `POST files/export/start {media, picked}` (feature `archive_export`) → 202 `{}`: copy
  every chosen file, each once, to the disk `media` (exFAT, FAT32 or NTFS), into its folder `ALP-Archive files`, by
  device, year, month and day. Nothing on the disk is changed; an export that stopped goes on when started again.
  `409 export.busy`, `409 export.nothing`, `409 media.busy`, `422 export.disk`. `POST files/export/stop` → 200.
- `state.export` (signed-in console only): `number` (another one for each export), `secret` (out of the Secret folder), `phase` `none`, `running`, `done` or `stopped`; `media`, `label`,
  `folder`; `files`, `all_files`, `bytes`, `all_bytes`, `same` (there already), `failed` (not readable), `large`
  (over 4 GB on FAT32), `seconds_left`; `error {key, message}`: `export.stopped`, `export.gone`, `export.full`,
  `export.archive`.
- **Less motion.** `prefs.less_motion` (off by default; `POST prefs {less_motion: true}`): the screen's moving pictures stand
  still at the moment that says most, and pages change without moving. An older alpd leaves it out: then they move.
- `state.work` (signed-in console only, else `null`; ADR 0061): everything that runs in the background, one line for each
  kind: `[{kind, state, waits_for, percent, seconds_left}]`. `kind`: a word of `alp_live::work::Kind`; `state`: `running`,
  `waiting`, `paused`, `stopping`, then for a short while `done`, `stopped` or `failed`; `waits_for` (only with `waiting`):
  `graphics_card`, `quiet`, `disk`, `internet`, `room`, `other_work`, `restart`; `percent` and `seconds_left`: `null` when
  not known. Never a name, a path or a number of files. The jobs' own answers are unchanged.
- **Colours (feature `colors`).** `prefs` has `accent` (`pine`, the default, `blue`, `green`, `violet`, `pink`, `teal`, `grey`), `home_color` and
  `lock_color` (`landscape`, the default, `sky`, `lavender`, `mint`, `rose`, `slate`). Names only.
- **The person's own photo behind Home and the lock screen (feature `home_photos`, ADR 0078).** `POST home/background {photo: <key of files/list>}`,
  `{picked: [steps]}` (as `files/chosen`: folders, single photos, what was found) or `{}` (a colour again) → 200. `422 home.no_photos`. `GET home/background` → `{picked}`: the larger choice, to change it. `GET home/background/photo?n=<number>` → the
  photo, or the `n`th of them (at most 500 take part; it starts again at the end). `state.home_photos`, while the
  archive is open, also on the lock screen (as is the photo; choosing one needs the sign-in): `{kind: "photo" | "photos", photos, change}` or `null`; `change` is another number after every choice.
  Never a file of the Secret folder: a photo that moves there later is no choice any more before its original is deleted,
  and a larger choice gives no photos while files are moving (`null`; `409 secret.move_busy` for a new choice).
- **Check all files for damage (feature `archive_check`).** `POST archive/check {}` → 202: the check of all files
  begins, or goes on from where it was stopped. It never begins by itself (ADR 0082); only alpd's own work on the disks comes first.
  `409 archive.not_open`, `409 check.degraded`, `409 check.repairing` (a mirror's disk still has to be put right,
  ADR 0067), `409 check.copying`. `POST archive/check/stop {}` → 200: it keeps its place (`held`)
  and goes on only when it is asked for again. Both only wake the watch; no request looks at the disks. `state.archive.check`:
  `{state: "none" | "running" | "paused", asked, held, goes_on, percent, last, repaired, lost}`. `goes_on`: paused
  for other work only, no press needed. After a power cut the next check reads from the beginning.
- **Single files of a disk (feature `pick_files`).** `POST media/import/list`, `media/import/chosen`, `media/import/ids`
  `{look, …}` are `files/list`, `files/chosen` and `files/ids` of the photos and videos the last look found, in the folders of the disk; `look` is
  `state.import.look`. Only while `state.import.phase` is `found`; when that look was for the Secret folder, these
  and `start` answer `403 secret.locked` while the folder is not open. `media/import/start {picked, look}` copies what is chosen, without
  `picked` everything.
  Files beside a photo (`.xmp`, `.aae`) go with their photo.
- `GET files/view?…&small=1` and `GET media/file?…&small=1`: a small picture for a grid. From a disk, the one the camera
  put into the JPEG (`Content-Type: image/jpeg; turn=90` when it has to be turned), else the picture itself up to 3 MB,
  else `422 media.type`. The photo itself is not read.
- The archive's name (feature `archive_name`): 1 to 40 characters, kept inside the archive, so it goes with the disk
  and an encrypted disk does not show it. `state.archive.name`: text or `null` (no name yet, or the console is signed
  out); while the disk is away, the last name seen. `password/setup` and `install/start` take `archive_name` (text or
  `null`) for the archive made next; an archive that has a name keeps its own. `POST archive/name {name, password}` →
  200 `{name}`; `422 archive.name`, `409 archive.not_open`, `409 archive.busy`, `500 archive.name_failed`. The phone's
  pairing code carries it as `n=`, cut when it would make the code too fine.
- `GET media/file?media=<id>&path=<JSON list, URL-encoded>`: only on an open disk;
  `GET` only (no `HEAD`); only `.jpg .jpeg .png .gif .webp .bmp .mp4 .m4v .mov .webm`
  and, always as `text/plain; charset=utf-8`, `.txt .log .md .csv .json .xml .ini
  .cfg .conf .nfo` (by name; never SVG or HTML: `422 media.type`). Headers: the type, `Content-Disposition: inline`,
  `Content-Security-Policy: sandbox; default-src 'none'`, `Accept-Ranges: bytes`,
  and (on every console answer) `X-Content-Type-Options: nosniff`, `Cache-Control:
  no-store`. One `Range` (206, at most 4 MiB per answer; 416 when outside the file);
  without `Range` a file is sent whole only up to 32 MiB (`413 media.too_large`).
  Text is a preview only: a text answer carries at most 256 KiB (the UI's `TEXT_MAX`),
  with or without `Range`; a larger text file without `Range` gets `413`.
  `Sec-Fetch-Dest`, when sent, must be `image`, `video` or `empty` (403). Paths are
  never logged.
- `POST media/eject {media}` → 200 `{}`: unmounted, and the id is forgotten (an old
  link gives 404); the next `state.media` gives the disk a new id.

Errors: `400 media.path`, `404 media.not_found` (unplugged, or ejected), `409
media.not_open`, `409 media.busy`, `413 media.too_large`, `422 media.refused`
(message says why), `422 media.type`, `500 media.failed`, `500 media.unreadable`.

### `POST /api/v1/live/archive/create-pool` → 202 `{ "job": Job }`

Installed system only (ADR 0028, `docs/plans/0.2.8-first-start.md`). No
body: the installer's first-boot seed names the disks. Needs the index open
(the password was chosen). Runs the `archive.create` job: checks the disks
against the seed, makes the encrypted pool, opens it. `409 archive.busy`
while a job runs; `400 archive.no_pool_plan` when there is no seed (state
`pool` is not `"waiting"`). A failed job carries `ALP-INST-005` (the disks
changed since installation) or `ALP-STO-008`; a retry resumes.
ADR 0029: the pool is made without LUKS when the level is `none` or
`console`; when the level cannot be read for sure the job fails with
`ALP-STO-008` before any disk is touched. On the ALP-OS stick without
encryption it answers `400 archive.pool_needs_encryption` (the plain folder
is the archive there), unless the seed opens an unencrypted archive again;
`400 archive.not_ready` while the hardware check has not said whether this
is the stick. A seed to open an old archive whose disks are not all
readable yet keeps `pool` at `"waiting"` (the job then fails, retryable);
`"reopen"` only once every disk was read and the archive is encrypted.

State gains `"pool": "none" | "waiting" | "reopen" | "made"`: `waiting` means setup
skips the "where" step and calls this instead.

With a pool, `archive` gains `missing_disks`: the screen names (from the
installer's disk list, else "disk N of M") of the pool's disks not
connected now, or connected but not readable when the pool was opened (ADR
0072). A pool opened with missing disks is read-only and carries
`error` `archive.disk_missing` (`ALP-STO-001`, level `now`), so the home
screen names the disk. A mirror whose disk drops out while it is open stays
writable: the same error says so, then `archive.disk_repair` (same code)
until the second copy is repaired (ADR 0067); a pool that could not open says which disks to
connect in its `archive.missing` message. Additive.

### `POST /api/v1/live/archive/reopen-pool` → 202 `{ "job": Job }`

Installed system only (`docs/plans/0.2.8-reopen-archive.md`). Body
`{"words": "<15 words>", "passphrase"?: "<serious-encryption passphrase>"}`.
State `pool` is `"reopen"` while the installer's seed asks to open an old
archive: setup shows a "Type your 15 recovery words" step instead of
"Preparing your disks" and calls this. Needs the index open. The words are
checked like `archive/recover` before the job starts (`400 recovery.format`,
`recovery.word_count`, `recovery.chain_code`, a typo with `index`); `400
archive.no_pool_plan` without such a seed; `409 archive.busy`; `429` while
password tries wait. Runs the `archive.reopen` job: every disk is checked
with the words first, then gets the new pool key, opens, and the record is
written from what is found. A failed job carries `ALP-STO-126`; its error
key is `recovery.wrong` when the words do not open every disk (nothing
changed; counts as a failed try), else `archive.failed`. A retry resumes.

**An archive on more than one disk (ADR 0041).** `POST archive/test-old {disk, words|password}` (`{disk}` alone without encryption) answers
`{opens, disks, missing}`: the connected disks of that archive and how many are not; `restore.left_it` when `disk` was taken out of its archive (ADR 0058). A `create-pool` or `reopen-pool` job fails with
`restore.one_missing` while one is missing, and changes nothing. With `{"without_lost": true}` it opens what is left, only to look and to copy
out; `restore.not_all_left` when that does not hold every file. Such an archive carries `error` `archive.look_only` (`ALP-STO-001`).

### `POST /api/v1/live/archive/cancel` → 202 `{ "job": Job }`

Body `{}`. Stops a running `archive.create` job (or the `erasing` step of a
`disk.format` job, see above): it answers at once with
`state: cancelling`; the job stops at its next check (within about a
second while reserving; a running program is stopped), removes only its
own `ALPArchive/archive.alp.partial` (the folder and its README stay),
makes the disk read-only again and ends `cancelled`. Calling it again while
cancelling is fine. Once the archive file has its final name the job is not
stopped any more and ends `done`.
Errors: `409 archive.not_creating` (nothing is being created),
`409 archive.busy` (an `archive.recover` job runs; it cannot be stopped).

### `POST /api/v1/live/password/check` → 200 `{}`

Body `{ "password": "…" }`. Checks the admin password without signing in
(no cookie, the console session is unchanged); for asking the password
again before a warning screen. Needs a signed-in console. Same back-off as
sign-in (shared counter). Errors: `403 password.wrong`,
`429 password.wait`, `409 index.missing`, `400 request.json`.

### `GET /api/v1/live/password/change` → 200 `{ "mode", "positions"?, "words", "passphrase" }`

(New 2026-12-22, ADR 0054, feature `password_change`.) What a change of the ALP-OS Password asks for;
alpd decides, never the client. Needs a signed-in console.
- `mode: "words"`: an encrypted archive with the words' check: `positions` are three numbers (1 to 12)
  chosen by alpd; the same positions come back until a change succeeds or 30 minutes pass unused (a wrong
  answer keeps them).
- `mode: "words_all"`: an encrypted archive made before the check: all `words` (12; 15 on an older
  paper), with the extra passphrase when `passphrase` is true (serious encryption); or the current password.
- `mode: "password"`: not encrypted (console password), or no recovery words, or no change key yet.
Errors: `409 password.change_none` (no password at all), `409 locked`, `409 encrypt.running`.

### `POST /api/v1/live/password/change` → 200 `{}`

Body `{ "words": { "<position>": "<word>", … } | "password": "…", "passphrase"?: "…", "new_password": "…",
"confirm": "…" }`. Mode `words`: the words at the three positions of the last GET (the old password is not
needed). Mode `words_all`: all words, or `password`. Mode `password`: `password`. `confirm` must equal
`new_password`; the new one has 8 to 128 characters, no control characters. Wrong words or a wrong
password count in the same back-off as sign-in. The new password replaces the old one on the index (new
key slot added and tested before the old one goes), the maintenance login, the folder archive's password
file and every archive disk's password slot (in the background). Phones keep their own passwords.
Errors: `400 password.mismatch`, `400 password.too_short`, `400 password.invalid`,
`403 password.words_wrong`, `403 password.wrong`, `429 password.wait`, `409 password.change_again`
(no positions: GET again), `409 password.change_busy`, `409 password.change_pending` (an interrupted change:
sign in again first), `409 password.change_none`, `500 password.change_failed` (ALP-KEY-200; the
old password still works), `400 recovery.word_unknown`, `400 recovery.checksum`, `400 request.json`.

### `POST /api/v1/live/reset` → 202 `{ "job": Job }`

(Changed 2026-11-03: a job, because an unprotected stick is now erased for
real. Before, the answer was 200 `{ "archive": "…" }`.)

Body `{ "password": "…", "confirm": "…", "erase_archive": false }`. "Start over" (before 2026-12-21
"Delete everything and start over"; the archive is kept unless `erase_archive` is `true`, see below). Needs a
signed-in console and the admin password (same back-off). The console is
signed out at once. Job id `reset` in `archive.job`, steps: `deleting` 0,
`overwriting` (only a safe delete, see below), `erasing`, then `done`; the job's
`message` then says what happened on the backup disk, and `lock.state` is
`setup`, `archive.state` `none`: first start.

What it does: Immich stops; on the backup disk only ALPArchive's own files
in the `ALPArchive` folder are deleted (the archive, its key files
`password.conf`, `recovery.conf`, `recovery.conf.new`, `README.txt`; the
folder too if it is empty then; any other file stays), and only after the
archive's id showed it is the one made with this stick; the stick forgets
the archive. The index on the stick:

- **Encrypted (levels 3, 4):** `cryptsetup erase` (every key slot: password,
  TPM, recovery), then its header with `wipefs` (logged if that fails; the
  key slots are gone already).
- **Unprotected (levels 1, 2):** the gallery database and thumbnails are
  plain on it, so the partition is erased for real (owner, 2026-11-03):
  every byte is overwritten with zeros, also one that reads as zero already (ADR 0097), then `blkdiscard` where supported;
  if that fails part-way, at least the first and last 16 MiB are, and the
  log says which. A power cut during it lands at setup, which finishes the
  erase first. On USB flash, wear-levelling can keep old copies in spare
  blocks: "very hard to recover", not "impossible".

Wi-Fi networks remembered on the stick stay. When the backup disk is not
plugged in, cannot be written, or holds another archive, nothing is deleted
on it (index only); the message says so in plain words. If deleting on the
disk fails, the index is not touched. Errors before the job:
`403 password.wrong`, `429 password.wait`, `409 archive.busy` (a job runs).
A failed job: `reset.failed`, code `ALP-STO-121`.

(Changed 2026-12-14, owner's 0.2.89 report: the next start was not a first
start, and nothing restarted.)

- **Never a password that opens nothing.** An encrypted index now goes in
  the same order as an unprotected one: the wipe marker
  (`index-wipe-pending`, the PARTUUID) first, then the config (synced),
  then `cryptsetup erase` and `wipefs`, then the marker goes. A power cut
  or a failed erase after the config is gone lands at setup, which
  overwrites the whole partition before it formats anything.
- **Nothing of the old setup stays.** Once the config is gone, so are
  `live/setup-done`, `live/setup-skipped`, `live/prefs.json` and the
  maintenance login's `live/admin.pwd` (and its `.tmp`)
  (`archive::FIRST_SETUP_FORGETS`), also when the erase stopped part-way;
  alpd's preferences in memory are reset. Wi-Fi networks stay.
- **Outcomes.** Config still there (nothing erased on the stick): `failed`,
  "please try again" (the password still works). Config gone: the stick is
  at setup whatever happens; an unfinished erase is said in the result and
  finished by the next setup. Only an old-setup file that cannot be removed
  fails then, with "restart the computer" instead of "try again".
- **Restart.** When everything is deleted, the job stays `running` at step
  `restarting` (percent 100, message "Done: …. The computer restarts in a
  few seconds.") for about 8 s, then becomes `done` while alpd starts the
  usual `power.restart` job (`state.power.job`). An encryption or an update
  being written refuses that restart as it refuses `power/off`; the
  message then says so. Meanwhile `password/setup`, `install/start` and
  the install-target calls answer `409 reset.running`. The screen keeps
  its reset page in front until the restart; the web console follows any
  `state.power.job` (also one asked for on the screen) with its
  shutdown page. Setup starts after the restart.
- **Only from the stick** (owner's decision 2026-12-15, option A): on an
  installed computer, or when it is not known that ALP-OS runs from the
  stick, `reset` and `reset/confirm` answer `409 reset.installed` before
  the password is checked, nothing deleted: "An installed ALP-OS cannot
  be started over yet." Its photos pool (`pool.toml` and the disks) has no reset
  yet.
- **Keep or erase the archive** (owner decision 2026-12-21): Start over always resets ALP-OS and its settings
  (the stick's index and old setup files, as above); the archive is erased only with `"erase_archive": true`
  in `reset/confirm` and `reset` (the older name `"erase_disks": true` counts too, unless `erase_archive` is
  given as `false`, which always wins). Absent or anything else
  (an older client too): **kept**. Kept means: a pool is closed and forgotten (`pool.toml` and any seed go,
  its disks are never written); an encrypted folder archive is closed and forgotten (its files, with
  `recovery.conf` and `password.conf`, stay); an unprotected folder is forgotten too, its disk not touched
  (review S1; with erase it goes as before: its photos stay, only its id file goes). The stick's index goes in both cases, and with it the pool key, so a kept encrypted archive
  opens again only with what it carries itself. Keep is refused with `409 reset.keep_unopenable`, nothing
  deleted, when alpd can tell that could never happen: an encrypted pool without committed recovery words on
  a connected member, or an open encrypted folder without `recovery.conf`, `password.conf` (or the old
  archive file's recovery token). Review B1: an encrypted archive that is recorded but cannot be looked at
  (no member of the pool connected or its key slots unreadable; the folder's disk not mounted, or the old
  archive file not open) is refused too, `409 reset.keep_unknown` ("Connect your photo disks first, or choose
  to erase the archive"), since the stick may hold its only key. The token of `reset/confirm` is bound to the answer: a keep token never
  runs an erase and an erase token never a keep (`400 reset.confirm`). `reset/confirm` echoes
  `"erase_archive"`; `erases` and `missing` are empty when keeping. The job's message names the kept disks
  ("… were kept as they are, with every photo on them; they open again only with the archive's 15 recovery
  words"). Re-attaching a kept pool in the next setup on the stick is not built yet (owner decision open).
- **A pool on the stick, erased** (a whole disk kept from the stick, or a two-disk copy; owner report 0.2.93):
  with `"erase_archive": true` (the client named the disks from `archive.disks` and said every photo on them
  is deleted). (Before 2026-12-21 a request without the flag was refused with `409 reset.pool`.) The job
  then closes the pool and quick-formats each connected member disk as one empty exFAT disk ("Photos"), refusing
  before anything is erased when a member is not as ALP-OS made it (another partition on its disk, a copied
  disk, the system's disk). `pool.toml` goes only after the disks; a run cut short is run again (an erased disk
  counts as not connected). The job's message names each disk erased or left.
  Review S4: `reset/confirm` answers `{"confirm", "erases": [names], "missing": [names]}`, the photo disks
  erased as connected now (the screen's last warning names them) and the members not found; its token is bound
  to that plan (each disk's id with diskseq and its PARTUUIDs). `reset` refuses with `400 reset.confirm` when
  the plan changed, and the job checks it once more after closing the pool (nothing erased if it changed). A
  plan that cannot be erased (a copied disk, another partition) is `409 reset.disks`, nothing deleted.
  **The two ways (2026-12-28, ADR 0097).** `reset/confirm` also answers `"safe_seconds"` (about how long writing
  over the connected disks, and a stick's index without a password, takes; guessed from a short read, `null` when
  there is no disk to erase) and `"encrypted"` (the pool's). `reset` takes `"way"`: `"quick"` (also when absent)
  or `"safe"`, the latter only with `"erase_archive": true` (else `400 request.json`). Safe: step `overwriting`
  with `done_bytes`, `total_bytes`, `bytes_per_second` and `seconds_left` over all the disks and the index; the
  partition table stays until each disk's end, so a run cut short is run again. The index of an unprotected
  stick is written over only then; quick, and a kept archive, empty it at once (discard, `wipefs`).
  Review S2: an encrypted pool's key slots are destroyed first on each disk (`cryptsetup erase`, then
  `wipefs -a`), so the photos left by the quick format can never be decrypted; a pool without encryption is
  only formatted quickly, and the screen's warning says old photos could still be found with recovery tools.

### `POST /api/v1/live/archive/recover` → 202 `{ "job": Job }`

Body `{ "partuuid": "…", "recovery_key": "…" }`. Only when this stick has
no archive yet (`archive.state = none`) and the candidate has
`has_archive: true`. Opens that archive with its recovery key (spaces,
dashes and case do not matter), gives it a new key inside this stick's
index and remembers it; Immich then starts with the photos already there.
The recovery key keeps working. Job id `archive.recover`, steps:
`checking` 10, `opening` 50, `done` 100.
Errors: `409 archive.exists`, `404 archive.not_found`,
`400 recovery.format` (not 64 letters), `409 archive.busy`,
`422 archive.refused`. Failed job keys: `recovery.wrong` ("This recovery
key does not open this archive.", or for `{password}` "This password does
not open this archive. …"), `archive.failed`.

### `POST /api/v1/live/recovery/create` → 200

(Changed 2026-10-24: 15 words, see the change list; the text below is the
old 64-letter key, which old archives keep.)

Body `{}`. Makes a new recovery key for the open archive (an extra key
slot on the archive, made by `systemd-cryptenroll --recovery-key`) and
returns it once. It is never stored on the stick or anywhere else: the
user prints it or takes a photo. A previous recovery key stops working.

```json
{ "recovery_key": "fkbl-…", "qr_text": "fkblrkiu-…", "qr_svg": "<svg …>…</svg>" }
```

`recovery_key`: 64 letters in 8 groups of 8 separated by `-` (systemd's
"modhex" alphabet `cbdefghijklnrtuv`, so no letter can be misread).
Errors: `409 archive.not_open`, `500 recovery.failed`.

### Console sign-in

- `POST /api/v1/live/console/signin` → 200 `{}` + cookie. Body
  `{ "password": "…" }` (the admin password). Errors: `403 password.wrong`,
  `429 password.wait`, `409 index.missing` (no password chosen yet).
- `POST /api/v1/live/console/lock` → 200 `{}`. Body `{}`. Locks now (the
  UI calls it for "Lock" and when its own idle timer ends).
- `POST /api/v1/live/console/activity` → 200 `{ "idle_lock_seconds": 300 }`.
  Body `{}`. The user is active; call it on input, at most every 30 s.
- Locked view of `GET state`: `archive.place.name` and `.label` and
  `network.ports[].ssid` keep their first character, the rest becomes `•`
  (at most 8); `phone.server_url`, `phone.account` and `chain.chain_id` are
  `null`; `hardware.report_file` is `null`. Free space, disk health
  (`archive.state`, `immich.state`), network state and photo counts stay.

### `POST /api/v1/live/gallery/delete` → 200 `{ "deleted": 3 }`

Body `{ "ids": ["<immich asset id>", …], "password": "…" }` (1–1000 ids).
Moves these photos and videos of the family account to Immich's trash
(kept 120 days). Errors: `403 password.wrong`, `429 password.wait`,
`400 request.json`, `409 archive.not_open`, `503 immich.starting`.

### `POST /api/v1/live/gallery/trash/empty` → 200 `{}`

Body `{ "password": "…" }`. Deletes the trash for good. Same errors.
The gallery itself (view, scroll, search in the kiosk) is not in this
change.

### `POST /api/v1/live/archive/forget` → 200 `{}`

Body `{}`. Only when `archive.state` is `missing`: this stick forgets that
archive so a new place can be chosen. The old `ALPArchive` file is never
touched (its record stays on the stick under another name).
Errors: `409 archive.forget` (archive open, or none set up),
`409 archive.busy`.

### `POST /api/v1/live/phone/pair` → 200

(Changed 2026-10-26, items 3 and 4: always 200 with the addresses and a
reason; phones use the main password; the answer below is the old one.)
Body `{}` or `{ "password": "…" }`. Makes sure the family account exists
and returns its login.

(Changed 2026-12-24, ADR 0073: every phone has its own password.) With
`{ "serial": "…" }` (from the answer of `pair/approve`) `password` is that
phone's own one, for five minutes after the approval. Else it is a password for
one sign-in of one phone: the same on every call until a phone used it or 24
hours have passed.

### `POST /api/v1/live/phone/login` (phone socket only)

nginx sends the phones' `/api/auth/login` here (ADR 0073). Body
`{ "email": "…", "password": "…" }`; the answer has the photo service's own
form, also for errors (`{ "message": …, "statusCode": … }`): 201, 400, 401, 503.

### `POST /api/v1/live/phone/reset` → 410

Removed 2026-10-26 (item 4): answers `410 phone.reset_gone`.

```json
{ "server_url": "https://192.168.1.23", "email": "family@alparchive.local",
  "password": "river-4821", "qr_svg": "<svg …>…</svg>",
  "qr_text": "https://192.168.1.23", "certificate_sha256": "AB:CD:…",
  "certificate_url": "http://192.168.1.23/",
  "certificate_qr_svg": "<svg …>…</svg>" }
```

`certificate_url` is a one-page site on the home network (plain HTTP,
port 80) with the server's certificate and short steps for Android and
iPhone; the phone installs it once, then the Immich app connects over
HTTPS. Pairing also starts the family chain behind the scenes when there
is none (`chain.state` becomes `member`).

The official Immich app (v3.3.3) cannot scan a login QR (VERIFIED: its
deep links only open photos/albums), so the QR holds only the address; the
user types email and password. Errors: `409 archive.not_open`,
`409 network.offline`, `503 immich.starting` (try again in a few seconds),
`500 immich.failed`.

### `POST /api/v1/live/chain/create` → 200

(Changed 2026-10-24: 8 words, see the change list.)
Body `{}`. Starts a new family chain. The 24 words (BIP-39, 256 bits)
belong only to the chain (like Brave Sync), not to the archive's key.

```json
{ "chain_id": "3f9c2a1be04d7781", "words": ["word1", "…", "word24"],
  "qr_text": "alparchive-chain:1:word1-word2-…-word24", "qr_svg": "<svg …>…</svg>" }
```

Errors: `409 chain.exists`.

### `GET /api/v1/live/chain/code` → 200

Same body as create: shows the words and QR again ("view the chain code",
as in Brave Sync). Errors: `404 chain.none`.

### `POST /api/v1/live/chain/join` → 200 `{ "chain_id": "…" }`

Body `{ "words": ["…", …] }` (24 words, any case, extra spaces ignored) or
`{ "qr_text": "alparchive-chain:1:…" }`.
Errors: `400 chain.word_count`, `400 chain.word_unknown` (the error object
also has `"index": 7`, 1-based), `400 chain.checksum` (words are real words
but not a valid set: one is probably wrong), `409 chain.exists`.

### `POST /api/v1/live/chain/leave` → 200 `{}`

Body `{}`. Forgets the chain on this stick (the words still work elsewhere).
Errors: `404 chain.none`.

### `POST /api/v1/live/power/off` → 202 `{ "job": Job }`

Body `{}` or `{ "restart": true }`. Stops Immich, closes the archive and
the index safely, saves, then powers off (or restarts). Steps, time
limits and the `power` state block: 2026-10-26 change, item 1.

### Terminal (stage F, feature `terminal`, 2026-11-04)

Plan and security rules: `docs/plans/live-terminal.md` (revision 2, review
T1-T6). Offered only when the image carries `alp-terminal.service` and ttyd.
Behind the console sign-in like every route (`401 console.locked`).

- `POST terminal/start {password}` → 200 `{ "url": "http://127.0.0.1:8413/<32 hex>/" }`.
  The password is checked every time, in the sign-in counter and back-off
  (`403 password.wrong`, `429 password.wait` with `retry_after_seconds`).
  `409 terminal.running` when a session runs; `409 terminal.no_password`
  when no ALP password was chosen (protection level 1, or setup);
  `500 terminal.failed` when the session did not come up. The address is
  given only here: never in the state or any log.
- `POST terminal/stop {}` → 200 `{}`, also when no session runs.
- State: `terminal: {"state": "off" | "running"}`, never the address.
- A session ends when the console locks (`console/lock`, the idle lock or
  a new sign-in), on `terminal/stop`, when its browser leaves (ttyd
  `--once`), after 10 minutes without input at the prompt, after one hour,
  and when alpd restarts. Then nothing listens on 8413: the old address
  answers nothing.

### Maintenance terminal (feature `admin_shell`, ADR 0043, 2026-12-14)

The screen opens it with Ctrl+Alt+Shift+T: a shell as `admin` on tty3, with
sudo (which asks the ALP-OS Password again). Behind the console sign-in.

- `POST admin-shell/start {password}` → 200 `{}`; alpd has switched the
  computer to tty3. `409 admin_shell.no_password` when no ALP-OS Password
  was chosen (checked before the password); then the password in the
  sign-in counter and back-off (`403 password.wrong`, `429 password.wait`);
  `404 admin_shell.unavailable` without the unit; `409 admin_shell.running`;
  `500 admin_shell.failed` when the unit or the switch to tty3 failed.
- `POST admin-shell/stop {}` → 200 `{}`, also when no session runs.
- State: `admin_shell: {"state": "off" | "running"}`.
- Ends on `exit`, when the console locks (also its idle lock), after the
  "Lock after" time without typing on tty3 (typing there keeps the console
  signed in), after one hour, and with alpd. Then tty1 comes back to the
  front. Each start and end is an `admin_shell` event (`started`,
  `stopped`) and a line in `/var/lib/alp/live/admin-shell.log` (UTC time,
  `opened`/`closed`, fixed reason); `500 admin_shell.failed` also when that
  line cannot be written.

### Settings terminal and the maintenance login (ADR 0047, 2026-12-18)

- State: `user_shell: {"state": "off" | "running", "archive": bool,
  "space": null | {"used": bytes, "limit": bytes}}`. `archive` is true while
  the user's home (its own file system on the pool, 10 % of the pool) is
  mounted; `space` is its use and size limit then.
- `POST console/tty2 {}` → 200 `{}`: shows the maintenance login on tty2
  (the screen's Ctrl+Alt+F2). No sign-in needed: that login asks admin's
  password itself. `500 console.tty2` when logind did not switch.

### People in photos (feature `faces`, ADR 0052, 2026-12-22)

Announced only where the image has `/usr/bin/alp-faces` (installed profile);
without it every `faces/*` call answers `404 faces.missing` (ALP-APP-100).
Signed-in console and an open index (`409 locked`) for every call. Off on
every box until `faces/on`. alpd runs `alp-faces` with one argument each (no
shell, empty environment but `PATH`, time limit, 1 MiB answer limit, at most
two at once: else `409 faces.busy`), as the user `alp-faces` inside the
timer's sandbox (`systemd-run --pipe --wait` with every sandbox line of
`alp-faces-sync.service`); only `faces/on` runs it as root (it makes the face
folder in the index and gives it to that user) and passes its answer on only after
reading it as a JSON object; anything else is `500 faces.failed`
(ALP-APP-101; never the program's error text). Code:
`crates/alp-core/src/live_faces.rs`; the page: `crates/alp-screen/src/people_page.rs`.

- `GET faces/review` → 200, the output of `alp-faces review`
  (`{"enabled": false}` or `{"enabled": true, "people", "groups",
  "more_groups", "questions", "photos_analysed", "answered"}`). alpd keeps
  the photo ids of every `face.asset` in it for `faces/face`.
- `GET faces/face?asset=<uuid>` → 200 `image/jpeg` (at most 4 MiB): the photo
  service's preview with the family key, only for a photo named in the last
  review (`404 faces.not_in_review` otherwise; forgotten when the console
  locks or faces are turned off); `500 faces.picture` when the preview is
  not a JPEG or too large; `403 request.forbidden` for a page of its own.
- `POST faces/on {}` → 200 `{"enabled": true}`; starts the timer when the
  photo service runs (alpd's 30 s tick starts it later otherwise, and only
  while faces are on). `409 faces.busy` while turning off.
- `POST faces/off {password}` → 202 `{"enabled": false}` at once (the
  ALP-OS Password, checked first with the sign-in back-off: `400
  request.json` without it, `403 password.wrong`, `429 password.wait`): alpd stops the timer
  and any run, then `alp-faces off` in the background (removes every face and
  person ALP-OS made in the photo service, then the face files); `review`
  answers `{"enabled": false}` meanwhile. An `off` that could not finish is
  tried again every 10 minutes while the photo service runs.
- `POST faces/answer {key: number, answer: "yes"|"no"|"not-a-face"}`,
  `POST faces/name-group {group: uuid, name}`, `POST faces/rename {person:
  number, name}`, `POST faces/merge {person: number, into: number}` (both are
  one; the name of `into` stays), `POST faces/delete-person {person: number, forget_faces?:
  bool, password}` (password as for `faces/off`) → 200, `alp-faces`' answer (`{"done": true}` or `{"queued": true}`).
  Names: 1 to 60 characters after folding spaces, no control characters, no
  direction marks; else `400 request.json`. `409 faces.busy` while turning off,
`409 faces.off` when face recognition was never turned on.

The screen asks the ALP-OS Password and the slide before `faces/off` and
`faces/delete-person`, and sends the password with them.

### Smart search (feature `smart_search`, ADR 0056, 2026-12-22)

Announced only where the image has `/usr/bin/alp-ml` (installed profile). Signed-in console
and an open index (`409 locked`). Code: `crates/alp-core/src/live_ml.rs`; the row:
`crates/alp-screen/src/search_page.rs`.

- `GET ml/status` → 200 `alp_ml::switch::Status`: `{"available", "model": "small"|"medium"|null,
  "on", "phase": "off"|"waiting"|"starting"|"indexing"|"ready"|"failed", "wait", "done",
  "total", "missing", "stopped", "per_hour", "last_secs", "hot": ["processor"|"card", °C]|null,
  "again_secs", "ended"}` (ADR 0094). `done` and `total` are counted in the photo service's
  database; `null` is "not known". `available` is false below rating 4, with too little memory, before the hardware
  check at start is done, and without `alp-ml`; the row then shows no switch.
- `POST ml/on {}` → 202, the status: turns on in the background (`plan_on`: remember, write
  `/run/alp/ml.env`, start `alp-ml.service`, settings, restart the photo service's server,
  start its smart search job). Only while the photo service runs; otherwise the rest is done
  when it runs. `409 ml.unavailable`, `404 ml.missing` (ALP-APP-103), `409 ml.busy` while a
  switch is still working; a failed step shows as `phase: failed` (ALP-APP-102).
- `POST ml/off {}` → 202, the status with `on: false`: the switch is forgotten at once; the
  settings go back to off, the server restarts, `alp-ml.service` stops. Stored numbers stay.
- `POST ml/scan/stop {}`, `POST ml/scan/start {}` → 202, the status: the photo service's search
  queue is paused or goes on, and that is kept over a restart. Start also tries again at once
  after a failure, and asks again for photos that were left out.
- `state.search`: the same object for Home, from a look that may be a little older; only for a
  signed-in screen, `null` while the index is closed.
- `GET gallery/search` (the gallery's page, as `/alp-search` on 8412): `{"state": "off"|"none"|
  "some"|"all"|"unknown", "done", "total", "soon", "stopped", "failed"}`.
- No password: nothing is lost either way, and Advanced asked for it on the way in.
- On by default once, at the first start where `available` (owner, 2026-12-22); a person's
  choice is kept (`/var/lib/alp-index/alp/ml/chosen`).

## Other errors

`404 request.not_found`, `405 request.method`, `400 request.json` (body is
not valid JSON or misses a field), `413 request.too_large`,
`401 console.locked` (message: "Sign in first."), `500 internal` (message: "Something went wrong inside ALPArchive. Restarting
the computer usually helps.").

## 0.2.5 changes (2026-11-03)

- **Recovery code in two steps (T42, security review 2026-11-01).**
  `POST recovery/create {password, replace?, passphrase?}` checks the ALP
  password (a wrong one counts in the back-off), answers 409
  `recovery.exists` when a code exists and `replace` is not true, binds the
  new code as `ALPArchive/recovery.conf.pending` and returns `words`,
  `recovery_key`, `qr_text`, `qr_svg`, `check` (three positions 1 to 15)
  and `expires_seconds` (900). `POST recovery/commit {words: {"<pos>":
  "<word>"}}` checks those words and renames the pending file to
  `recovery.conf` (422 `recovery.commit_wrong`; after 5 tries 410
  `recovery.commit_gone`; 410 `recovery.expired`; 409
  `recovery.no_pending`; 409 `recovery.disk_missing`, nothing changed; 409
  `recovery.old_left`: the new code is the valid one, the old one is not
  removed yet, commit again finishes it). `POST recovery/cancel` forgets it. Cancel,
  timeout, console lock and an alpd restart keep the old code; a stale
  pending file is deleted when the archive opens. Unencrypted archives
  answer 409 `recovery.not_encrypted` (create and check). A committed
  replacement adds the event `recovery.replace done` (no words, no disk).
- **Setup finished (T09).** `POST setup/finish` keeps
  `/var/lib/alp/live/setup-done` on the stick's Live state; `state.setup =
  {finished}`. The UI opens the everyday screens after a restart when it is
  set. Reset everything removes it.
- **Features.** `state.features` lists what this alpd can do, so the Live UI
  0.2.4 console shows only those flows. Today: `recovery_commit` (the two-step
  code above; the UI reads `check` as its `confirm` positions). Without
  `setup_progress` the UI calls `setup/finish` when setup ends.

## 0.2.5 feedback changes (2026-11-08, Storage Engineer; T54, T58)

**Alert levels (feature `status_levels`, ADR 0023).**
- **Every error object has `level`:** `note` | `action` | `now` | `critical`. It comes from its catalog code's `severity`, otherwise from its key (answers to what was typed are `note`), otherwise `action`.
- **`state.alerts`** is `[{key, level, message, code}]`: the standing problems.
  - space on the stick and on the backup disk (`index.space_low|full`, `archive.space_low|full`);
  - the archive's `error`;
  - Immich paused (`space.full`);
  - the computer too hot (`system.too_hot`, now, ALP-HW-110; `state.system.too_hot`);
  - the archive disk's own SMART check: `archive.disk_wear` (action), `archive.disk_failing` (critical, ALP-STO-117). A disk that does not answer keeps what it said last; one that is not connected raises neither until it is back.
  - the check of all files, started by the person (`archive.check`: `state` `running`, `paused` or `none`, `percent`, `last`, `repaired`, `lost`; `null` without a pool): `archive.damaged` (now, ALP-STO-127) while the last check found damage without a good copy. No check runs while a disk of the mirror still has to be put right after it came back (ADR 0067); asking for one answers `check.repairing`.
  - `archive.safety` (0.3, ADR 0055): `{"disks": "one_disk" | "mirror" | "all_space", "repairs": bool}`; `repairs`: damage is put right from a second copy. `null` without a pool.
  - `archive.adding` (0.3, ADR 0058), `null` unless a second disk is joining or leaving: `{"state", "why", "percent", "bytes_done", "bytes_total", "seconds_left", "disk", "first", "can_leave"}`. `state`: `starting`, `copying`, `paused` (`why`: `busy`, `work`), `reopening`, `closed`, `away`, `trouble` (`why`: `new_disk`, `no_room`, `damaged`, `other`), `checking` (`why`: `held` when the person stopped it), `repairing` (the first disk missed files that only the new one has; `why`: `null` while they are copied back, `away` when a disk has to be connected first, `failed`: `retry` tries again; `can_leave` is `false`), `leaving` (with any of these `why`). `disk`: the new one; `first`: the one with the full copy. `safety.disks` stays `one_disk` until it is done.
  - `archive.add_disk_refused`: why no disk can be added now (`folder`, `adding`, `two_disks`, `look_only`, `not_open`, `connected_again`, `older_copy`, `copy_unknown`), `null` when it can.
  - `archive.replaces` (0.3, ADR 0068): the broken disk that can be replaced now, by name, or `null`.
- **`live/disks`** gives each disk `level` from its health (spec block 10): healthy `null`, wear `action`, failing `now`, or `critical` for the disk that holds the archive.
  - The list is empty when everything is fine.
- **`state.status`** is the most serious alert, or `{"level": "ok", "key": null, "message": null, "code": null}`.
- **While the status is `critical`:**
  - `gallery/delete` and `gallery/trash/empty` answer `409 archive.critical`;
  - new phone uploads get 503 from nginx (`POST /api/assets`, `PUT /api/assets/<id>/original`), and the app tries again later.
  - **Still allowed:** formatting another USB disk, recovery, export, Files and the disk check (review R6).
  - Critical comes only from alpd's own checks, and clears only when a later check passes (R7).

**Disks (features `disks`, `events`, `disk_check`, `disk_eject`, ADR 0022).** See `GET live/disks`, `GET live/events`, `disks/eject`, `disks/check` and the 2026-11-08 additions to `disks/format/estimate` and `disks/format` above.

**Screen settings (T56; features `prefs` and `display_modes`).**
- **`state.prefs`** is `{natural_scrolling: bool, ui_scale: 0.25..3|null, home_background: "blue", ui_dark: bool, ...}` (`ui_dark`: the top bar's light/dark switch, off by default; `work_panel`: the panel of running work on Home, ADR 0061; `status_window`: the status window on Home, on by default, and while it is on the top bar has no bell; `info_window`: a list of `system`, `network`, `disks` shown in the status window instead of on Home). `null` means automatic (`display.auto_scale`). The lock screen sees it too (it needs the scale). `ui_scale` is kept in whole percent and for the screen in front only, at its resolution (ADR 0095): another screen has its own.
- **`POST live/prefs {…}`** takes any subset of those keys and answers `{prefs}`. An unknown key or a value not in the list gets `422 prefs.invalid`, and then nothing changes. Kept on the stick in `/var/lib/alp/live/prefs.json` (written atomically, checked again when read); Start over removes it.
- **`state.display`** is `{width_mm, height_mm, auto_scale}`. The size comes from the screen's EDID (base block only, after a header and checksum check; `null` when unknown). `auto_scale` is the listed step nearest to about 96 effective DPI, or 1. No EDID text (monitor name, serial) is ever sent.
- **`GET live/display/modes`** → `{modes: [{id, width, height, refresh, native, current}]}` for the first screen. `refresh` is in Hz. `id` is the position in this list. `503 display.unavailable` when the screen cannot be asked (no kiosk running).
- **`POST live/display/mode {id}`** → `{revert_in: 15}`. The screen switches. Unless `POST live/display/mode/keep {}` comes within 15 s, it switches back by itself (a black screen needs no answer). One change at a time: `409 display.busy`. An unknown `id`: `404 display.not_found`. The screen refusing: `500 display.failed`.
- **`POST live/display/mode/revert {}`** → `{}`: go back at once (the Revert button). Nothing waiting: `409 display.no_pending`.
- **`POST live/display/mode/keep {}`** → `{}`. The mode is kept, and set again each time the kiosk starts, but only on the same screen (a hash of its EDID identity). Nothing waiting: `409 display.no_pending`.
- **`POST live/display/brightness {percent}`** (feature `screen_brightness`, ADR 0059) → `{brightness}`. 10 to 100, else `400 display.brightness`; kept for the next start. `state.display.brightness` is the brightness now in percent, or null where the screen has its own buttons (then `display.no_brightness`).
- **`GET live/keyboard`** (feature `keyboard_layouts`, ADR 0059) → `{layouts, switch, pending, offered: [{id, name, short}], most}`. **`POST live/keyboard {layouts, switch}`** → `{try_seconds}`: null when layouts were only added (kept at once), else 120: the layouts from before come back unless **`POST live/keyboard/keep {password}`** follows (typed with the new layouts; no password field when the computer has none); **`POST live/keyboard/revert`** goes back at once. **`POST live/keyboard/next`** switches to the next layout, also while locked. Errors: `400 keyboard.layout | none | most | latin | switch`, `409 keyboard.busy | no_pending`, `keyboard.failed | no_keyboard | not_saved` when the computer could not do it. `state.keyboard` is `{layouts, switch, names: [{id, name, short}], pending}`, `pending` the seconds left or null.
- **`POST live/sound {volume?, output?}`** (feature `sound`, ADR 0059): `volume` 0 to 100, `output` an id from `state.sound.outputs`; both are kept for the next start. **`POST live/sound/test {}`** plays two tones and answers at their end. Errors: `400 sound.volume | sound.output`, `sound.none` with nothing to play on, `sound.failed`. `state.sound` is `{volume, output, outputs: [{id, kind, detail}]}`, null while no sound system runs (no sound card) and on a locked screen; `kind` is `speaker | headphones | hdmi | usb | line | digital | other`, `detail` the monitor's or USB device's own name or "".
- **`POST live/network/speed {}`** (feature `speed_test`, ADR 0059) starts the internet speed test, or does nothing while one runs. `state.speed_test` is `{running, mbps, at, error}` (`error.key` `speed.offline | speed.failed`), null on a locked screen; forgotten at a restart. **`POST live/network/settings/keep`** answers `400 network.no_address` when a fixed address did not come up.
- **`GET live/disks`** also gives each disk `hours`, `damaged` (null: the disk does not say), `asleep` (the other values are from when it was awake), `link {kind: usb | sata | nvme | other, mbps, usb2_only}` (`usb2_only`: the USB disk says that it has only USB 2; null: not known), `free_bytes` (null unless ALP-OS has the disk open), `ssd`, `stick` (a USB stick or card) and `empty` (null unless every partition is open).
- **`prefs.screen_off_seconds`** (feature `screen_off`): 300, 600, 1800 or 0 (never). The native screen acts on it.
- `display_modes` is listed in `features` only when the image has `wlr-randr`.
- **Settings from before (ADR 0041).** `state.archive.earlier_settings` is `true` while an archive without encryption keeps the settings of an earlier system with another ALP-OS Password. **`POST live/settings/earlier {password}`** brings them back with that password (`422 settings.earlier_wrong` when it is not the one); `{leave: true}` goes on without them. `settings.earlier_failed`: they could not be read.
- **Lock after (feature `idle_lock_pref`).** `state.prefs.idle_lock_seconds` is 60, 300 (default), 900 or 1800, set through `POST live/prefs`. There is no "never" (Security, 2026-11-08); anything else gets `422 prefs.invalid`. alpd's own idle lock and `console.idle_lock_seconds` follow it.

## 0.2.7 (2026-11-15): the gallery on a new stick (ADR 0025)

- **`state.immich.restoring`** (bool): the gallery's database is being put back from the backup disk after the disk was opened with a new stick. `state.immich.state` is `starting` meanwhile, and `detail` says "Bringing your gallery back from the backup disk. This can take some minutes." No new call: it starts by itself.
- **`state.immich.restore_ask`** (bool, feature `restore_ask`, 2026-11-16): the archive is not encrypted (a folder on a disk or, since 2026-12-24, a pool) and holds a gallery backup; nothing is restored until the person answers. `POST gallery/restore {"restore": true|false}` (console sign-in) gives the answer: `200 {}`; `409 restore.not_asked` when nothing is waiting. `false` starts an empty gallery. Meanwhile `state.immich.state` is `starting` and `restoring` is true.
- While it runs, calls that need the photo service's owner answer `immich.starting` as during a normal start.
- Turning off: the `immich` step of the `power.off` job may take up to 30 s longer (one more backup of the gallery's database when photos came in since the last one).

### First setup place and lock-screen facts (0.2.8, owner decision 2026-11-25)

- `setup.place`: `choose` (running from a USB stick, nothing set up, the
  installer is available: the first setup step is where ALP-OS lives:
  install on a disk, or keep running from the stick with archive disks),
  `installed` (installed on a disk from this stick: remove the stick and
  restart; setup goes on on the installed disk), or `done`. Order on the
  stick: place, then password, then the archive, recovery code and phone.
  The install itself keeps using `install/disks|plan|start`.
- `install/disks` gives each disk `usb_drive` (2026-12-30): a USB disk that says
  itself that it is a hard disk or an SSD, so it may be one of two disks. With two
  disks, `install/plan|start` and `archive/disk/add` (and its `check`) refuse a USB
  stick, a memory card and a USB disk that does not say what it is: `disk.stick`.
- `system.temperature_c`: the hottest hwmon or thermal-zone sensor in whole
  degrees Celsius, `null` without sensors. Also in the locked view.
- Locked view: `phone.phones` (the count) always shows; hiding `phones`
  hides the device names only.
