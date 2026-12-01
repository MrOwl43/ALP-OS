<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0031 — The same address after a restart, and the name alparchive.local

- **Status:** proposed 2026-12-01 (needs code review: firewall change)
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

T-INST-01 boots the installed disk twice without `-uuid`. If QEMU's
product UUID is then all zero (expected, not yet seen in a run), systemd
refuses it and the machine ID is random there too; the test prints a note
saying whether it changed. Its DHCP checks do not depend on that.

## Decision

1. **DHCP identity from the network card.** Both `.network` files
   (`80-alp-wired`, `80-alp-wireless`) set `[DHCPv4] ClientIdentifier=mac`
   (client ID = 01 + the card's address) and `[DHCPv6]
   DUIDType=link-layer`. The router sees the same client after every
   restart and update, and normally gives the same address. iwd connects
   with the card's permanent address (`AddressRandomization=` default
   `disabled`, iwd.config(5); ALP-OS does not set it). A different network
   card (another USB adapter) is a different client, as expected.
2. **No lasting machine ID for now.** Writing one to the state partition
   would have to happen before PID 1 sets it (systemd reads it before any
   ALP-OS unit runs, and journald, networkd and others use it at once), for
   example as a `system.machine_id` credential or kernel command line,
   which the UKI, the same file for every computer, cannot carry. Not needed for
   DHCP once (1) holds; left for a later ADR if the journal or other
   services need it.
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
   services (`disable-user-service-publishing=yes`).
5. **Firewall:** mDNS from the RFC 1918 ranges to 224.0.0.251:5353; mDNS
   from port 5353 to port 5353 on this computer's own addresses (direct
   answers, used by avahi's conflict detection); IGMP queries to 224.0.0.1
   and 224.0.0.251 (otherwise switches with IGMP snooping stop forwarding
   mDNS queries after their membership timeout). IPv6 mDNS stays closed.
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
  by client ID or by hardware address.
- One new package, `avahi-daemon` (and its libraries; version fixed by the
  image's snapshot, VERIFY in the next build manifest), one UDP listener
  (5353) reachable from the home network only. It parses network packets,
  so it is a new attack surface on the LAN; avahi is Debian-maintained and
  the spec chose it.
- The DHCP client ID now reveals the card's address to the router, which
  sees it anyway in every frame.
- A fixed ("static") address or a router reservation remain the user's
  choice outside ALP-OS; an Advanced setting for a fixed address would be a
  new screen and needs an owner-approved flow first.

## Tests

- `tests/ci/check-network.sh` (in `just check` and CI): the `.network`
  files, the avahi configuration, resolved, the exact firewall rules,
  `nft -c` where an unprivileged network namespace is available.
- T-INST-01 parts 2 and 3: the installed disk starts twice with the same
  network card; the DHCP client ID is `01525400123456` and the client ID
  and address are the same both times; avahi resolves `alparchive.local`
  to the DHCP address; the firewall has the two mDNS rules.
- T-LIVE-01: the same client ID, avahi and mDNS rule checks on the stick.
