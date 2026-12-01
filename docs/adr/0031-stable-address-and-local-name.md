<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0031 — The same address after a restart, and the name alparchive.local

- **Status:** proposed 2026-12-01 (needs code review: firewall change;
  review round 1 fixes applied)
- **Date:** 2026-12-01
- **Spec reference:** block 9 (network and firewall: networkd DHCP,
  avahi-daemon for mDNS, mDNS from the local link), block 7 (first boot
  announces `alparchive.local` via avahi), block 1 (avahi-daemon in the
  package list); ADRs 0015, 0017

## Context

Field bug, installed 0.2.86 on a laptop over Wi-Fi: after a restart the
home router gave the computer a different IPv4 address. The phone app was
paired with the QR's address list (`a=`) and could no longer reach the
server.

Root cause (evidence from upstream sources, not yet from the laptop's
journal):

1. The image never has a lasting machine ID. mkosi 26 writes
   `uninitialized` to `/etc/machine-id` when `MachineId=` is not set and
   there is no `mkosi.machine-id` file (mkosi(1) v26); ALP-OS sets neither.
   The root is read-only EROFS and `systemd.volatile=state` makes `/var` a
   tmpfs, so `/var/lib/dbus/machine-id` is gone too. systemd 257
   (`src/shared/machine-id-setup.c`) then takes the ID from a credential,
   or, only in a VM (KVM/QEMU/Xen/Amazon), from the SMBIOS product UUID,
   and otherwise a **random** one, mounted over `/etc/machine-id` for this
   boot only. On a laptop (no VM, no credential) that is a new ID on every
   start. Live and installed systems behave the same; `/var/lib/alp` (the
   state partition) is mounted later and does not hold it.
2. systemd-networkd's DHCPv4 client ID defaults to `ClientIdentifier=duid`
   with `DUIDType=vendor`, "hashed contents of machine-id"
   (systemd.network(5), networkd.conf(5), v257). So every start is a new
   client to the router.
3. Routers that hand out leases by client ID (most do, RFC 2131/6842)
   then give a new address. Routers that use only the hardware address
   would not have shown the bug.
4. Second path, same cause: a network card without an address of its own
   (some USB-Ethernet adapters; the kernel marks the address "random")
   gets one from udev's `MACAddressPolicy=persistent` (systemd's
   `99-default.link`), which hashes the machine ID with the device name
   (`src/shared/netif-util.c`, `net_get_unique_predictable_data`). So such
   an adapter got a new hardware address on every start too, and with it a
   new DHCP client whatever the client ID setting.

## Decision

1. **DHCP identity from the network card.** Both `.network` files
   (`80-alp-wired`, `80-alp-wireless`) set `[DHCPv4] ClientIdentifier=mac`
   (client ID = 01 + the card's address) and `[DHCPv6]
   DUIDType=link-layer`. The router sees the same client after every
   restart and update, and normally gives the same address. iwd connects
   with the card's permanent address (`AddressRandomization=` default
   `disabled`, iwd.config(5); ALP-OS does not set it). A different network
   card (another USB adapter) is a different client, as expected.
2. **The machine ID from the firmware: `systemd.machine_id=firmware`** on
   the kernel command line (`image/mkosi.conf.d/g-network.conf`; mkosi
   appends it to the UKI's command line). systemd 257 then takes the
   machine ID from the SMBIOS system UUID on real hardware too
   (`src/core/main.c` sets `MACHINE_ID_SETUP_FORCE_FIRMWARE`; the value is
   in the code but not yet in the v257 manual, so T-INST-01 checks it is
   on the command line). Effects: the same machine ID on every start of a
   computer, so adapters without their own address keep the address udev
   gives them (Context 4), and the journal and DHCPv6 fallback stay stable.
   A missing, all-zero or all-FF UUID falls back to a random ID, as before
   (then only such adapters still change). Known limit: some cheap boards
   ship the same placeholder UUID; two such computers would share a
   machine ID, which matters only if both use address-less adapters on the
   same network. A Live stick moved to another computer gets that
   computer's ID, which is right. Nothing in ALP-OS stores data under the
   machine ID (it was random until now). No `.link` file is added: systemd
   offers no other source for a stable generated address
   (systemd.link(5) v257: `persistent` is the machine ID, `random` and
   `none` change on every start for such adapters).
   Privacy (review round 2): /etc/machine-id now holds the raw firmware
   UUID, readable by every local user and recorded as `_MACHINE_ID` in
   every journal entry; on some brands the UUID is derived from the serial
   number. Accepted for a household appliance with no remote logins, with
   two rules: support bundles carry plain-text journal lines only (never
   export or JSON journal formats, which include `_MACHINE_ID`), and the
   Immich containers must not see /etc/machine-id (to be checked in the
   next build). Re-check the option on every systemd upgrade.
3. **No `RequestAddress=`.** It is a fixed address in a static file;
   remembering the last lease would need a runtime drop-in and stale
   addresses on another network. With (1) the router already returns the
   same lease; networkd itself asks for the address it still holds when a
   link reconnects.
4. **A name that survives an address change: mDNS with avahi-daemon** (the
   tool the spec names; systemd-resolved keeps `MulticastDNS=no`, and avahi
   refuses a second stack with `disallow-other-stacks=yes`). avahi answers
   only for `alparchive.local` (fixed `host-name=alparchive`), IPv4 only
   (`use-ipv6=no`, no AAAA records: the firewall takes 443 over IPv6 only
   from local ranges, so a global IPv6 address would make a phone wait),
   publishes no services, no HINFO, no workstation record, no browse
   domain, no wide-area DNS-SD, no reflector, and programs cannot publish
   services (`disable-user-service-publishing=yes`). `rlimit-core=0`,
   `rlimit-nproc=3` (the daemon and its chroot helper; the manual says not
   below 2). `check-response-ttl` stays `no`: it would drop every packet
   without IP TTL 255, queries included, and the manual warns newer mDNS
   clients may not send that; the firewall checks TTL 255 on direct
   answers instead. A drop-in restarts avahi after a fault
   (`Restart=on-failure`, 5 s, at most 10 times in 10 minutes), and the
   image ships the `dbus-org.freedesktop.Avahi.service` alias itself, so
   D-Bus activation works whether or not the package scripts made it.
   Note: the Live image runs Chromium as the kiosk, the installed image
   does not (native screen, ADR 0028). Chromium has its own mDNS code
   (WebRTC local-address hiding); with `disallow-other-stacks=yes` it
   cannot bind 5353, which the kiosk does not need. The kiosk is unchanged.
5. **Firewall** (exact rules in `etc/nftables.conf`, reviewed list in
   `tests/ci/check-network.sh`):
   - mDNS from the RFC 1918 ranges to 224.0.0.251:5353;
   - mDNS from port 5353 to port 5353 on this computer's own addresses,
     only with IP TTL 255 (RFC 6762 section 11: a real mDNS answer is sent
     with TTL 255, so a routed one is dropped); used by avahi's conflict
     detection;
   - IGMP membership queries only (`igmp type membership-query`), to
     224.0.0.1 and 224.0.0.251. RFC 4541 section 2.1.2 asks snooping
     switches to forward 224.0.0.x traffic like mDNS on all ports anyway;
     the rule is for switches and Wi-Fi access points that do not (for
     example multicast-to-unicast conversion), which send it only to
     members that answer queries;
   - IPv6 mDNS stays closed.
   **Two departures from spec block 9's "mDNS from the local link"**,
   both narrower: (a) direct (unicast) answers on port 5353 are accepted
   too, but only from port 5353, with TTL 255, to this computer, and from
   the RFC 1918 ranges; (b) the source must be in the RFC 1918 ranges, like
   443, so a link-local (169.254/16) or other non-RFC 1918 home network
   (for example 100.64/10 behind some providers' boxes) gets no mDNS
   answer. Such a network reaches the server by address only, as before.
6. **Certificate:** unchanged. The server certificate already names
   `DNS:alparchive.local` and the CA's name constraint permits it; when the
   address does change, alpd's 5-minute check (`tls::ensure`, first run 60 s
   after start) re-issues the server certificate from the same CA with the
   new address and reloads or restarts nginx, and phones keep trusting the
   CA. A phone that connects by name is not affected by the address at all.

## What the phone app needs (separate repository)

- Try `https://alparchive.local` (port 443) as well as the QR's addresses,
  and keep it as the first or fallback address; check the certificate
  against the pinned CA exactly as for addresses (the server certificate
  names `DNS:alparchive.local`).
- After a successful connection by name, refresh the stored addresses (for
  example from what the name resolved to). Android resolves `.local` names
  in the system resolver from Android 12 and iOS natively; VERIFY in the
  app repository for the minimum versions the app supports, and fall back
  to an mDNS query (NsdManager / Bonjour) where needed.

## Two ALPArchive servers on one network

avahi notices the clash and renames the second server `alparchive-2.local`
(logged). Its certificate does not name that, and a phone paired with the
second server that asks for `alparchive.local` reaches the first one, whose
certificate does not chain to its pinned CA: the connection is refused (no
data goes to the wrong server) and the app falls back to its address list.
Safe, not seamless. A later fix, if wanted: a unique name per server under
the existing name, for example `<short id>.alparchive.local`: the CA's
name constraint (`permitted;DNS:alparchive.local`) already allows
subdomains (RFC 5280), so no phone would have to pair again, whereas a name
like `alparchive-xxxx.local` would be outside the constraint and need a new
CA. That needs avahi to publish an extra address record and the QR to
carry the name: an owner decision.

## Consequences

- The same address after restarts and updates on routers that key leases
  by client ID or by hardware address, also with USB-Ethernet adapters
  that have no address of their own (when the firmware has a real UUID).
- One new package, `avahi-daemon` (and its libraries; version fixed by the
  image's snapshot, VERIFY in the next build manifest; `docs/components.md`),
  one UDP listener (5353) reachable from the home network only. It parses
  network packets, so it is a new attack surface on the LAN; avahi is
  Debian-maintained and the spec chose it.
- The DHCP client ID now reveals the card's address to the router, which
  sees it anyway in every frame. The machine ID equals the firmware's
  system UUID, which any local root process can read anyway; ALP-OS sends
  neither over the network.
- A fixed ("static") address or a router reservation remain the user's
  choice outside ALP-OS; an Advanced setting for a fixed address would be a
  new screen and needs an owner-approved flow first.

## Tests

- `tests/ci/check-network.sh` (in `just check` and CI): the `.network`
  files, the kernel command line, avahi's configuration (only reviewed
  settings), its alias and restart drop-in, resolved, the exact mDNS/IGMP
  firewall rules, `nft -c` where an unprivileged network namespace is
  available.
- `tests/lib/mdns-probe.py --self-test` (in `just check` and CI).
- T-NET-01 (base group): mDNS on the wire. A second guest network card is
  carried over UDP to the host (`-netdev dgram`); the host sends real mDNS
  query frames: from 100.64.77.2 no answer, from 192.168.77.2 an answer.
  The same was checked locally with Ubuntu's avahi 0.8 and the image's
  firewall in a throwaway network namespace (veth): private source
  answered, 100.64 source not; without the firewall both answered.
- T-INST-01 parts 2 and 3: the installed disk starts twice with the same
  network card and firmware UUID; the DHCP client ID is
  `01525400123456` and client ID and address are the same both times. The
  client ID is the real assertion: QEMU's user network gives 10.0.2.15 to
  any client. The machine ID is the same (`systemd.machine_id=firmware` is
  on the command line; in a VM systemd would use the UUID anyway). avahi
  resolves `alparchive.local` to the DHCP address, announces no services,
  its D-Bus alias exists, and the firewall has the mDNS rules.
- T-LIVE-01: the same client ID, avahi and mDNS rule checks on the stick.
- Test VMs use `-nic user,restrict=on` where nothing needs the internet.
