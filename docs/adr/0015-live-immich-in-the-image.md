<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0015 — Live: Immich inside the signed image

- **Status:** accepted (owner goal for Live alpha 0.2, task T03)
- **Date:** 2026-10-25
- **Spec reference:** blocks 8, 9; ADR 0005 #1/#5/#7, ADR 0009, ADR 0011,
  ADR 0014; plan `docs/plans/live-immich.md`

## Decision

1. **Immich v3.3.3 with machine learning off**, three upstream images
   pinned by digest in `image/immich/images.lock` (server, Immich's
   Postgres 14 + VectorChord, valkey 9). The ML image is not shipped.
2. **Images inside the signed root, read-only, loaded on first start**
   (plan B of the Immich plan, 2026-10-25): `just _stage` downloads them
   with `image/immich/fetch.sh` (every blob digest-checked, cached in
   `out/immich-images`) and hard-links them into `image/immich-images`;
   `image/immich/import.postinst` checks the digests again and copies the
   compressed blobs (`dir:` format) to `/usr/lib/alp/immich-images`.
   On start, the user unit `immich-images.service` runs
   `/usr/lib/alp/alp-immich-load` as `immich`: its rootless podman unpacks
   any image whose pinned ID (config digest) is missing into its own store
   in the index (about 2.5 GB, minutes on a stick; again only after an
   update changes an image). Plan A (a pre-unpacked store in /usr) was
   dropped: mkosi 26 builds without root and maps one ID, so layers with
   other owners (e.g. `/etc/gshadow` root:42) cannot be unpacked at build
   time (build failed: "insufficient UIDs or GIDs"). Nothing is ever pulled
   from the network (`Pull=never`); Immich updates and rolls back with the
   system. Old images are not removed in the alpha. `ALP_IMMICH_IMPORT=0`
   builds without images (Immich cannot start then).
3. **Size:** the EROFS root is zstd-compressed (`image/repart.d/10-root.conf`
   `Compression=zstd`, done earlier, ADR 0009). Estimate from the plan:
   images ~0.82 GB compressed (already gzip) plus the system; T-BUDGET-01 enforces the Live limit of
   ADR 0009 (4 GB).
4. **Rootless Quadlet pod under `immich` (uid/gid 50000, subuid
   50001–54096)**: `/etc/containers/systemd/users/50000/`. Container root
   is host uid 50000 (no `User=`), the uid the archive's exFAT/NTFS disk is
   mounted with (ADR 0014). Only `127.0.0.1:2283` is published.
5. **Start and stop with the index and the archive:** `alp-immich.service`
   (not at boot; alpd starts it; `PartOf=` both, mount-point conditions)
   runs `alpctl live immich prepare`, then `loginctl enable-linger immich`
   and starts `user@50000.service`; stopping disables lingering again.
   **No lingering at boot**, because logind would start the user manager
   before the index (the user's home) is open: the linger file lives in
   `/var/lib/systemd/linger` on the tmpfs `/var` and only while the unit
   runs. Lingering is needed at all because since systemd 256 the user
   manager's own PAM session (class `manager`) does not keep the user
   alive, so logind would stop a manager started without a session
   (QA review 2026-10-25, pam_systemd(8)). Prepare: index
   folder `immich` (owned 50000) bound at `/var/lib/immich` (home, podman
   store, Postgres, valkey, thumbnails); originals `upload`, `library`,
   `backups` in `/var/lib/alp-pool/files/immich` bound at
   `/run/alp/immich/originals`; a random database password kept in the
   index and written to `/run/alp/immich/db.env` (0600, uid 50000).
   Database dumps go to the archive (`backups`), next to the originals, so
   losing the stick does not lose them.
6. **nginx in front, TLS with a device CA in the index:**
   `/usr/lib/alp/alp-live-tls` makes a small CA (10 years,
   name-constrained to `alparchive.local` and private IPv4 ranges) and a
   server certificate (825 days) naming the address the phone uses,
   renewed by itself when the address changes; keys stay in
   `/var/lib/alp-index/alp/tls` (encrypted index; moved from the state
   partition of `docs/security/nginx-live.md`, owner: "stored in the
   index"). nginx therefore runs only with Immich. Port 80 serves only a
   static certificate page and `alparchive.crt` (the console shows its QR);
   nftables opens 80 and 443 for private source ranges only.
7. **Family account with a short password** (owner): generated (word +
   4 digits) or chosen by the admin (6–64 characters), shown on the console,
   kept in the index. The admin account is used through an API key only.

## Evidence

- Versions and digests: `docs/plans/live-immich.md` section 2 (registry
  APIs, 2026-10-18); Debian package versions there (snapshot
  20261016T023245Z).
- `Compression=zstd` in repart and `CONFIG_EROFS_FS_ZIP_ZSTD=y`: plan
  section 2 and ADR 0009.
- Unit tests: `crates/alp-live/src/immich.rs` (password rules, mountinfo
  parsing, db.env, fingerprints, storage v2 paths).

## Not verified (VERIFY on CI / real hardware)

- The postinst import inside the mkosi sandbox (podman pull with overlay
  as root, `mkosi-chroot`, 6 GiB free), the measured image size, and
  `Environment=ALP_IMMICH_IMPORT` pass-through.
- Rootless podman using the read-only additional store in place (shifted
  owners, read-only locks), Quadlet reading `users/50000`, `Notify=healthy`,
  pasta's loopback publish and the source address Immich sees (trusted
  proxy, login rate limit), cgroup limits under `user@50000.service`
  started without a session; file capabilities lost by the owner shift.
- Postgres and Immich on the index (btrfs, `chattr +C`) and on gocryptfs
  over exFAT/NTFS (`uid=50000`).
- The certificate script (OpenSSL 3.5 commands, name constraints on
  Android and iOS), installing the CA on Android and iPhone, and whether
  the Immich app trusts a user CA or needs "allow self-signed".
- Memory on a 4 GB machine; T-IMMICH-01..05 on CI.
- `user@50000.service` staying up under runtime lingering (systemd 257
  logind) and stopping cleanly through `disable-linger` + `systemctl stop`.
- Opaque directories in the imported layers: the store is written by a
  root podman (opaque markers as `trusted.overlay.opaque` xattrs, or
  whatever the mkosi sandbox's user namespace allows), while rootless
  native overlay only honours `user.overlay.*` (`userxattr`); a layer that
  replaces a directory could show the lower layer's files. Also whether
  the image's root filesystem (erofs) keeps those xattrs and the 0:0
  whiteout devices. Check with `getfattr -d -m - ` on the store and a
  file listing inside the running containers.
- The FUSE scope ordering (`Before=alp-immich.service
  alp-live-archive.service`, `vault::mount_args`) at shutdown: Immich
  stops, the folder is unmounted, then the daemon's scope.

## Consequences

- The system image is much bigger; every Immich update is a system update.
- The first start of a new archive takes minutes (database set-up).
- Phones trust the device CA once; a new address needs no new install.

## Addendum 2026-12-14: start the unpack early, at full speed

**Problem (laptop, build 0.2.89):** on first boot the phone app got 502
for about 19 minutes (`Immich_log_2026-12-11T005937.272276.log`); later
boots also took minutes. Causes found in the start chain:

1. The unpack (`alp-immich-load`, about 2.5 GB into the store in the
   index) began only after the **archive** was open, although the store
   does not live on the archive.
2. `immich-images.service` ran with `Nice=10` and
   `IOSchedulingClass=idle`: on a USB stick the idle class is starved by
   any other disk use (journal, screen), so the unpack crawled.
3. After 10 minutes of "starting" alpd called the start stuck and offered
   "Restart gallery"; a restart stopped the user manager and threw the
   half-done unpack away.
4. Postgres and valkey use `Notify=healthy` with `HealthInterval=30s`.
   podman 5.4.2 runs the first check at the container's start (too early)
   and the next one 30 s later (`libpod/healthcheck_linux.go`
   `startTimer`), so every boot waited about 30 s for nothing.
5. While Immich was down nginx answered phones with a bare 502 page.

**Decision (owner: unpack as early as possible, at full speed, and show
progress; not "ship it pre-unpacked"):**

- New system unit `alp-immich-images.service`: needs only the index
  (`PartOf=`/`After=alp-live-index.service`). alpd starts it right after
  the index opens (setup password step, unlock, boot with an open index;
  not while encrypting later is pending). `alpctl live immich
  prepare-store` binds the index's immich folder at the user's home and
  makes the progress file; then linger, `user@50000.service`, and the
  user's `immich-images.service`. Only the unpack runs early: the photo
  service itself (`alp-immich.service`, the pod, nginx) still waits for the
  archive (rule of 2026-12-05). `user@50000.service` now waits for the
  index only; the pod's units keep their archive conditions and
  `alp-immich.service` starts them by name. `alp-immich.service` wants the
  new unit and is ordered after it (at shutdown the pod stops before the
  manager), and is `PartOf=` it.
- `immich-images.service`: no `Nice=`, `IOSchedulingClass=best-effort`,
  `IOSchedulingPriority=7`: full speed when alone, gives way to the screen.
- Progress: while podman unpacks an image the loader counts the layers
  podman has finished (its `overlay-layers/layers.json`, by blob digest or
  by the config's `diff_ids`) every 3 s, so the bar moves inside the big
  server image. alpd shows "Unpacking the photo service: N% done (once
  after setup or an update)…" on the setup phone step (screen and web
  console, via `immich.detail` / the pairing reason) and the gallery's
  waiting page. If the layer list cannot be read, progress falls back to
  whole images. The loader logs "immich: <image> unpacked in N s".
- While the loader is busy alpd's "stuck" clock (and its restart kick)
  waits; the 10 minutes start when the unpack ended.
- Postgres and valkey get a startup check every 2 s
  (`HealthStartupCmd`, `HealthStartupInterval=2s`, no retry limit): when it
  passes podman starts the regular check at once (`recreateHealthCheckTimer`),
  so the unit is ready a moment after the service answers.
- nginx (443): a 502 from Immich on `/api/`, the login and
  `/.well-known/immich` becomes 503 with `Retry-After: 30` and an
  Immich-shaped JSON body ("ALPArchive is starting its photo service…").
  The pairing route is unchanged.
- Images already in the store were skipped before (pinned ID check); kept.

**Expected timings (estimates, to be measured):** first boot: the unpack
now overlaps the rest of setup (choosing the disk, password, archive
creation); without the idle class it should take a few minutes on a USB
3 stick instead of about 20. Later boots: about 25 s less waiting for the
database and cache, and the manager start and image check overlap the
archive opening.

**Measure (CI and the laptop):** T-IMMICH-01 prints `TIMING` lines (seconds
from the console API to the first photo-service answer per round; unit
start times of the unpack, the archive and the photo service; the
loader's "unpacked in" lines) and fails on a 502 while the service
starts. On the laptop: `journalctl -b _UID=50000 | grep "unpacked in"`,
`systemd-analyze` times of `alp-immich-images.service`,
`alp-live-archive.service` and `alp-immich.service`, and how long the
phone app shows "starting" on first and later boots.

**First CI run (49393969576, 2026-12-14):**
- Live (T-IMMICH-01 round 1): the unpack unit started 4.7 s before the
  archive unit; unpack times on the CI runner: server 28 s, Postgres 9 s,
  valkey 3 s (about 0.86 GB shipped); the photo service answered as soon
  as the host asked.
- Installed (T-IMMICH-03) found a race the early start makes likely: the
  pod unit had no order against the loader, started 9 s into the unpack,
  and creating it (its pause image) opened the store; containers/storage
  then dropped the pull's unfinished layer ("layer not known") and the
  loader failed, so the photo service never started. Fixed: `immich.pod`
  `Requires=`/`After=immich-images.service` (like the three containers),
  and the loader tries a failed pull once more.
- T-IMMICH-01 read the pairing answer once, at a fixed moment; since 0.2.89
  the phone password appears there only after the family account is made,
  which can be a moment after the photo service answers. The test now
  waits for it (at most 4 minutes).

**Not verified (VERIFY on CI / laptop):** the layer-list progress on real
podman (falls back to whole images if the names differ); `HealthStartup*`
through Quadlet 5.4.2 with `Notify=healthy`; the user manager started by
`alp-immich-images.service` while the archive is missing (pod units skip
on their conditions, `immich-images.service` runs); the Immich app's
behaviour on the 503 answer. Known limit: if the archive closes while the
unpack runs, `alp-immich.service` stops the manager and the unpack goes on
only when the photo service starts again.

### Correction 2026-12-15: the installed system unpacks onto the pool

The combined 0.2.89 branch also moves Immich's data on an installed system
onto the pool (`@immich`, bound at the index's immich folder when the pool
opens). The early unpack ran before that bind, into the index (combined CI
run 49512123164, T-IMMICH-03 reopen: the unpack started at 38 s, the pool
opened at 64 s, Immich never answered). Now `alp-immich-images.service` runs
only once the store is in its lasting place (`alpctl live immich
store-ready` as `ExecCondition=`): on Live the index, on an installed system
(pool seed or record present) the bound `@immich`. It is ordered after and
part of `alp-live-archive.service`, so on an installed system it starts right
after the pool opens and stops before the pool closes. On Live nothing
changes.

The same runs showed two side effects of the faster start. T-PAIR-01:
`alp-live-tls` ran from alpd (pairing) and from the photo service's start at
the same time, and its fixed temporary names broke one run
(`pair.certificate_not_served`); the script now takes a lock (`flock`), and
`check-live-tls.sh` runs six at once. T-LIVE-02: the photo service now
really runs during the 2 GB test boots and ran out of memory next to the
password checks (argon2); the test now uses the product's minimum memory
(4 GB, `profiles/generic-x86_64.toml`).

### Correction 2026-12-17: owner's 0.2.92 laptop test (logs from the owner's report drive)

Evidence (laptop with 16 GB RAM, so memory was not the cause):
1. First boot (`boot-log-2.txt`): the unpack took 343 s (server) + 163 s (Postgres) + 24 s (valkey), about 9 minutes
   on the stick, then `immich-pod/postgres/valkey/server skipped, unmet condition check
   ConditionPathIsMountPoint=/run/alp/immich/originals`: the archive was not open in that boot.
2. Second boot (`boot-log-previous.txt`): the archive opened at 14:52; Postgres and valkey then restarted every 5 s
   (counter above 100) with "image not known", exit 125.
3. 15:03:54 "Restart gallery" made `alp-immich.service` fail in `alpctl live immich prepare`: "the place for the photo
   service's data is not open yet" although the archive was open.
Root cause of the vanished images (confirmed with the disk worker's timeline): the owner's archive was a POOL made
during setup. The index opened first and the images unpacked into `/var/lib/alp-index/immich` (the immich home and
podman's store). The pool opened later and `pool::show_immich` bind-mounted its empty `@immich` over that folder, so the
unpacked store was hidden ("image not known") while `immich-images` still counted as done. Restart failed in 5 s
because `store_ready` guessed "installed" from a pool file and wanted the bind.
Decisions:
- Podman's image store now lives apart from the data folder: `rootless_storage_path = "/var/lib/alp-store"`
  (storage.conf; VERIFIED with podman 5.4.2: `podman info` shows it for a rootless user), a mount point that
  `prepare-store` binds. Live: from `/var/lib/alp-index/immich-store`, a sibling of the data folder, so the early unpack
  stays valid whatever the pool does. Installed (`/var` not RAM): from `@immich/store` on the pool, as commit 6314673
  needs (the index is 1 GiB there), only once the pool is bound. Live is told from installed by `/var` being a tmpfs.
- The data folder (`/var/lib/immich`) is bound only by `alpctl live immich prepare` (the photo service, after the
  archive is open), never by the early unpack. With a pool recorded, `prepare` refuses until `@immich` is bound at the
  data folder (the database must never be written into the index and hidden later); the waiting screen says so.
  `store_ready` does NOT accept an open archive in place of the bind (an earlier version of this fix did; reverted).
- Kept: the user's `immich-images.service` without `RemainAfterExit` (every pod start re-checks the store, so a lost
  store is unpacked again and shown as unpacking); alpd starts a unit that was skipped before the archive opened once
  the archive is mounted; the containers end as failed after 12 starts in 10 minutes; `alp-immich-load` stages blob
  copies in the store folder (`/var/lib/alp-store/tmp`) instead of `/var/tmp` (RAM on Live; not the cause on 16 GB).
- Earlier in this round: a busy unpack with no progress for 30 minutes no longer holds the 10-minute clock; "Restart
  gallery" clears failed marks and restarts the unpack unit when the loader did not finish; the gallery state says it
  waits for the archive disk when it is closed.
- Test: T-SCREEN-03 part B (pool made on Live) and B2 (after the restart) now check that the unpack finished, the
  store is mounted and podman knows all three images (CI only; not run here).
Pairing: the device certificate never needed the photo service; the setup and web console now say plainly after the
slide that the phone is paired but photos are not ready (with the reason), and the approved `pair/v1/status` answer
carries `photo_service` so the app can wait instead of looping on 503 (additive; the app change belongs to
Alparchive-mobile). The 9-minute unpack on a USB stick is slow but real; it overlaps setup.

### Correction 2026-12-23: owner's 0.2.95 laptop test

**Ready means over TCP.** On its first start Postgres runs a passing server for its own setup that listens on the unix
socket only (upstream `docker-entrypoint.sh`, `docker_temp_server_start`: `listen_addresses=''`). `pg_isready` without a
host asked that one, so the database counted as ready too early, and `immich-server` ended three times before it stayed
up. Both health checks now ask `127.0.0.1`, as the photo service does. VERIFY on the next first setup: no
`immich-server.service` failure in the boot log.

**A small save on the stick no longer waits behind the unpack.** The owner waited about 5 minutes for the recovery
words. Making them saves one small file in the index (`keys/pool-recovery.state`, two syncs; confirming saves a few more), and it
is shown only after that. Linux lets up to a fifth of the memory wait to be written, and the unpack fills that at once;
with dm-crypt and Btrfs a sync then waits behind all of it. Model (btrfs on dm-crypt on a virtual disk that writes 3 MB/s,
fed without a pause): one save took 216 s. `index::limit_unwritten` now lets at most 16 MB wait for the index's file
system (`/sys/fs/btrfs/<uuid>/bdi/max_bytes` with `strict_limit`): the same save took 2 to 8 s, at the same write speed.
64 MB gave 18 to 63 s; dm-crypt's `no_write_workqueue` alone 50 to 62 s. Pausing the unpack was not needed.

The limit alone makes the unpack slower: podman's staged copies, some of which were deleted before they reached the
stick, are now always written. So the loader also stages in the user's RAM folder when 6 GB of memory is available and
the image fits there; otherwise, and for the try after a failed pull, next to the store as before. Same model, a pull of
300 MB (two runs each, except the limit alone):

| | a save during the unpack | unpacked | all on the stick |
|---|---|---|---|
| 0.2.95 | 158 and 169 s | 180 and 195 s | 224 and 227 s |
| limit alone (little memory) | 0.6 to 0.7 s | 242 s | 243 s |
| RAM staging alone | 104 s twice | 5 and 6 s | 127 and 129 s |
| both (16 GB laptop) | 0.2 to 5.2 s | 117 to 119 s | 118 to 120 s |

Both are kept: RAM staging alone still makes the owner wait minutes for the words. It does say "unpacked" much earlier,
because the data still waits in memory; the model does not unpack anything, so how much of that a real podman gains is
not known. On a computer with little memory the photo service starts about a third later, in return for the words.

VERIFY on a laptop with a real stick (its speed, cache and flush times are not modelled): the line "recovery code made:
password check N s, saving it N s" (0.2.95 logged nothing there, so the cause is shown in the model, not by its log),
and the "unpacked in" lines (0.2.95: 583, 173 and 58 s).
