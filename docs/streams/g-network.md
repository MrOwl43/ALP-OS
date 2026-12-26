<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Stream G — Network

## Plan: Settings > Network, automatic or a fixed address (ADR 0045)

Owner request (2026-12-14): automatic (DHCP) or a manual IPv4 address
(address, prefix or netmask, gateway) and DNS servers. Owner decision: only
this basic part now; the password-locked advanced part (active port,
bonding, load balancing, failover) is a later branch.

Files:
- `crates/alp-network`: checks, the stored file
  (`/var/lib/alp/live/network.json`, version 1) and the networkd runtime
  files (`/run/systemd/network/70-alp-manual.network`, DNS drop-ins on the
  `80-alp-*` DHCP files). Unit tests for every rule and the writer.
- `image/units/alp-network-config.service` (+ sysinit wants link):
  `alpctl network write` before networkd, after the state mount.
- alpd: `crates/alp-core/src/live_api_network.rs` (routes
  `network/settings`, `/keep`, `/revert`; 120 s way back unless kept;
  password where one exists), `state.network.ipv4_mode`,
  `settings_pending`, feature `network_settings`.
- Screen: `crates/alp-screen/src/network.rs` (GTK) and `netset.rs` (logic,
  tested); web console `ui/live/app.js`, `api.js`, mock; texts `en.json`;
  OpenAPI `api/alpd.openapi.yaml`.
- `tests/ci/check-network.sh`: the unit's order and the file name.
No firewall change, no new package, no contract change beyond the OpenAPI
entries.

## Plan: stable address after a restart (0.2.87 field bug, ADR 0031)

Bug: on the owner's laptop (installed 0.2.86, Wi-Fi) the home router gave
the computer a different address after a restart; the phone app, paired
with an address list, lost the server.

Files:
- `image/extra/usr/lib/systemd/network/80-alp-wired.network`,
  `80-alp-wireless.network`: `[DHCPv4] ClientIdentifier=mac`,
  `[DHCPv6] DUIDType=link-layer` (identity from the network card, not from
  the per-boot machine ID).
- `image/mkosi.conf.d/g-network.conf`: `avahi-daemon` (named by spec blocks
  1, 7 and 9 for mDNS; version pinned by the image's `Snapshot=`).
- `image/extra/etc/avahi/avahi-daemon.conf`: answers only for
  `alparchive.local`, IPv4 only, publishes no services, no wide-area, no
  reflector, no other mDNS stack.
- `image/units/multi-user.target.wants/avahi-daemon.service`: started at boot.
- `image/extra/etc/nftables.conf`: mDNS UDP 5353 to 224.0.0.251 from the
  private IPv4 ranges; IGMP queries (so switches keep sending mDNS to us).
- `image/extra/etc/systemd/resolved.conf.d/10-alp.conf`: comment only
  (resolved keeps mDNS off; avahi is the one stack).
- Tests: T-INST-01 parts 2 and 3 (two starts of the installed disk) get a
  network card and check the DHCP client ID is the card's address and the
  same both times, and that avahi answers for alparchive.local; T-LIVE-01
  checks avahi and the firewall rule on the stick; `tests/ci/check-network.sh`
  (in `just check`) checks the files without a VM.
- Docs: ADR 0031, `docs/security/firewall-live.md`.
No new crate, no Rust change, no contract change, no new screen.

Review round 1 (applied): TTL 255 on direct mDNS answers; IGMP membership
queries only; spec departures recorded; avahi restart drop-in, D-Bus alias,
rlimits; `systemd.machine_id=firmware` (USB-Ethernet adapters without their
own address); T-NET-01 (mDNS on the wire via `-netdev dgram`,
`tests/lib/mdns-probe.py`); `restrict=on` for test VMs; avahi in
`docs/components.md`.

**Needs code-reviewer approval before merge (firewall change).**

## Status

Minimal block 9 pieces for ALP-OS Live step 1 (done by the stream A
session, owner asked for Live network first):
- `image/mkosi.conf.d/g-network.conf`: systemd-timesyncd, nftables, iproute2.
- `80-alp-wired.network`: DHCP on every physical wired port (built in or USB).
- `/etc/nftables.conf`: input policy drop; loopback, established, required
  ICMP/ICMPv6, DHCPv6 replies from the link. No services open yet.
- T-LIVE-01 checks DHCP address and the drop policy.
- 0.2.87: stable DHCP identity and `alparchive.local` by mDNS (ADR 0031).

**Needs code-reviewer approval before merge (firewall is a sensitive area).**

## Open

- Two ALPArchive servers on one network: avahi renames the second one
  (`alparchive-2.local`), which its own certificate does not name; its
  phones fall back to the address list. A unique name per server under
  `alparchive.local` (for example `<id>.alparchive.local`) would fit the
  CA's existing name constraint; owner decision (ADR 0031).
- The phone app (separate repo) must try `alparchive.local` too.
- Settings > Network (ADR 0045) needs VM and real-network checks (listed in
  the ADR and the PR) before it is called done.
- Should a fixed address survive "Start over"? (reset does not know
  `network.json` yet): owner question.

## Audit fixes 12, 16, 17, 18 (2026-12-23, M/audit-net)

Addresses (private IPv4 only, one rule), phone certificates end with their
CA and warn 60 days before (ADR 0066), alpd's events are in the state, and
locking closes every dialog and empties typed secrets (`lockdown.rs`).
Pairing changes need the code-reviewer before merge. Not checked on a VM or
a real screen; a T-SCREEN check for locking with a dialog open is open.
