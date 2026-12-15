<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0045 — Settings > Network: automatic or a fixed address, and DNS servers

- **Status:** proposed 2026-12-14 (code review round 1 done, fixes applied;
  VM and real-network checks listed below)
- **Date:** 2026-12-14
- **Spec reference:** block 9 (systemd-networkd, DHCP by default; nftables
  admits the home network from private ranges only); rules 2.2 (plain words,
  safe defaults); ADRs 0031 (stable DHCP identity, alparchive.local), 0040
  (console API on Unix sockets)

## Context

The owner asked for a "Network" section in Settings: automatic (DHCP) or a
manual IPv4 address (address, prefix or netmask, gateway) and DNS servers.
Owner decision: build only this basic part now. The password-locked advanced
part (choose the active port, bonding, load balancing, failover) is a later
branch; the stored settings and the API must be able to grow into it, but
none of it is built (no speculative UI).

Facts that shape the design:

- The root is read-only EROFS and `/etc` comes from the image; `/var` is a
  tmpfs (`systemd.volatile=state`). The stick's plain state is mounted at
  `/var/lib/alp` by `alp-live-state.service` before `sysinit.target`; the
  console preferences already live there (`/var/lib/alp/live/prefs.json`).
- systemd-networkd (systemd 257 in Debian trixie, checked in a trixie
  container) reads `.network` files from `/usr/lib`, `/run` and `/etc`
  `systemd/network`, sorted by name across all three; the first file that
  matches a link wins; drop-in folders `<name>.network.d/*.conf` in any of
  the three apply to a file wherever it lives; `networkctl reload`
  reconfigures every link whose matching file was added, changed or
  removed (networkctl(1), systemd.network(5)).
- The console API is reachable only from this computer (ADR 0040): the
  native screen and, on the frozen Live line, its local kiosk. Nobody can
  change the network from another computer, so a person who changes it is
  standing at the screen.

## Decision

1. **Where the setting lives.** The kept settings are one small JSON file,
   `/var/lib/alp/live/network.json` (not secret; next to `prefs.json`).
   Format version 1:
   `{"version":1,"mode":"dhcp","dns":[]}` or
   `{"version":1,"mode":"manual","port":"<mac>","address":"192.168.1.50","prefix":24,"gateway":"192.168.1.1","dns":["192.168.1.1"]}`.
   The advanced part adds fields under version 2 (for example a list of
   ports, a bond); version 1 readers refuse other versions and fall back to
   automatic. No file means automatic: the image's DHCP files, unchanged.
2. **How networkd gets it.** As runtime files in `/run/systemd/network`,
   written by `alp-network` (`crates/alp-network`):
   - `70-alp-manual.network` for a fixed address: `[Match]
     MACAddress=<port> Kind=!*`, `DHCP=no`, `Address=`, `Gateway=`, `DNS=`;
     IPv6 stays automatic (`IPv6AcceptRA=yes`, `DUIDType=link-layer` as in
     ADR 0031), `LinkLocalAddressing=ipv6` (no 169.254 address next to a
     fixed one), `IgnoreCarrierLoss=3s` (as the Wi-Fi file). "70" sorts
     before the image's `80-alp-wired.network` / `80-alp-wireless.network`,
     so it wins for that one port; every other port keeps DHCP.
   - `80-alp-wired.network.d/50-alp-dns.conf` and the same for wireless
     when DNS servers are chosen: `DNS=` and `UseDNS=no` for DHCPv4, DHCPv6
     and router advertisements, so only the chosen servers are used, on
     every port, in both modes.
   A new unit, `alp-network-config.service` (`After=alp-live-state.service`,
   `Before=systemd-networkd.service`, only when the file exists), runs
   `alpctl network write` at start, so the computer never asks the router
   first. A missing, unreadable or refused file means automatic, and a
   failure of the unit does not stop networkd. alpd writes the files again
   at its own start and on every change, then runs `networkctl reload` (only
   when a file changed).
3. **The port.** A fixed address applies to one port, by hardware address
   (names can change): the port of the kept fixed address while it is
   plugged in; else the port that carries the connection now (wired before
   Wi-Fi); else one with a cable; else any wired port. On Wi-Fi the fixed
   address follows the card, so it is used on every Wi-Fi network the card
   joins; the form says so. Choosing the port
   is the advanced part's job. A different adapter plugged in later gets
   DHCP, which keeps the box reachable.
4. **Strict checks in alpd** (the trust boundary), on the API's input and
   on the stored file read back (a hand-edited file gets the same checks):
   - mode `dhcp` or `manual`;
   - the address in one of the RFC 1918 ranges (10/8, 172.16/12,
     192.168/16: the firewall's `LAN4`), with the whole subnet inside that
     range (prefix at least 8, 12 or 16), prefix at most 30, not the
     network or broadcast address; prefix as `24`, `/24` or a contiguous
     netmask such as `255.255.255.0`;
   - the gateway in the same subnet, not the address itself, not the
     network or broadcast address;
   - DNS: at most three, no duplicates, IPv4 or IPv6 unicast (no loopback,
     multicast, broadcast, unspecified, link-local or IPv4-mapped); at least
     one in manual mode (there is no DHCP to supply one);
   - every value reaches a file as a parsed address or number, never as the
     typed text, so nothing typed can add a line to a networkd file.
5. **The ALP-OS Password.** `POST network/settings` needs it (checked with
   the same counter and back-off as sign-in) wherever one exists. Protection
   level 1 and first start have none; the console is open to anyone there,
   so nothing is asked.
6. **The rollback rule.** A change is applied at once and kept in memory
   only. It goes back by itself after **120 seconds** unless the screen
   answers "Keep" (`POST network/settings/keep`), which writes the stored
   file. "Undo" (`…/revert`) goes back at once. Because only a kept change is
   stored, a restart of alpd or of the computer in the waiting time also goes
   back (the files are written again from the stored settings). While one
   change waits, another is refused.
   Failures never pass for done (review round 1): when networkd's reload
   fails, alpd remembers that a reload is owed and the next write reloads
   even if the files already match; a change whose way back fails (after a
   minute of tries), or that neither applied nor went back, stays waiting,
   so Undo and Keep stay offered. Saving "Automatic" again also makes
   networkd match the kept settings. One lock serializes every change of
   the files; the state the screens read never waits for networkd. 120 s instead of the screen mode's 15 s:
   enough to check from a phone that the archive still answers. The page
   says so and shows the port's address now.
   Keep is a person's answer at the screen, not a network test: the console
   is local only (ADR 0040), so a person can keep a setting that a phone
   cannot use. The waiting text asks them to check from a phone first; the
   way back is to set Automatic again.
7. **mDNS and the firewall.** avahi follows address changes by itself (it
   watches the kernel's addresses), so `alparchive.local` answers with the
   fixed address. The firewall checks the *source* of incoming connections
   against `LAN4`/`LAN6`; a fixed address inside RFC 1918 changes nothing
   there.

## A public ("static internet") address

Not accepted (rule 4). What would happen if it were: the firewall admits
443, 80, 8415 and mDNS only from private sources, so phones on a network
of public addresses (a business line with a routed public subnet) would be
refused, and the archive would answer nobody but the screen; mDNS would
answer nobody. The computer would also sit directly on the internet with
only the firewall in front (spec block 9 wants nothing exposed). Accepting
one would need a firewall rule for "this computer's own subnet" and an owner
decision; the 100.64/10 ("carrier-grade") range is refused for the same
reason (ADR 0031 already leaves such networks without mDNS).

## API (console only)

- `GET network/settings` → `{settings, port: {name, kind, mac, address} |
  null, current: {address, prefix, gateway}, pending: {settings,
  seconds_left} | null, revert_after}`.
- `POST network/settings {password, mode, address?, prefix?, gateway?,
  dns?}` → `{revert_in}` or `{unchanged: true}`. Errors:
  `network.mode|address|prefix|gateway|dns|port` (with a plain sentence),
  `network.busy`, `network.failed`, password errors.
- `POST network/settings/keep`, `POST network/settings/revert` →
  `{}` or `network.no_pending`; keep can fail with `network.not_saved`.
- `state.network.ipv4_mode` (`dhcp`/`manual`) and
  `state.network.settings_pending` (seconds left or null); feature
  `network_settings`.

## Consequences

- One new unit and one new runtime directory written by alpd and alpctl
  (as root, as before). No new package, no firewall change.
- networkd now waits for the stick's state mount at start (udev settle up
  to 30 s plus the mount, usually about a second), also without a stored
  file (the unit's condition is checked when it would run). Accepted: alpd
  and everything after it waited for the same mount already.
- "Delete everything and start over" goes back to automatic (owner
  decision 2026-12-15): alpd removes `network.json`, drops a waiting
  change and writes the DHCP defaults at once, after the wipe succeeded.
  A box on a fixed address may then get a new address from the router.
- No error catalog code is added: every refusal is an input message shown
  next to the form; the automatic way back is logged (`journalctl -t
  alpd`).

## Tests

- `crates/alp-network` unit tests: every validation rule (addresses,
  prefixes and masks, gateway, DNS, port), the stored file round trip and
  refusal of hand-edited or other-version files, the exact networkd lines,
  and the writer (create, replace, remove, nothing changed → no reload,
  other files untouched).
- `crates/alp-core` (`live_api_network.rs`): password and validation
  before anything is written, apply → waiting → keep stores it, no answer →
  goes back by itself, undo → back at once, a second change refused while
  one waits, an old timer leaves a newer change alone, a failed reload is
  done again and a change that could not go back stays waiting; port
  choice; the `ip -j` parser.
- **Needs a VM or a real network (not run on this Mac):** networkd picks
  `70-alp-manual.network` over `80-alp-wired.network` after `networkctl
  reload` and drops the DHCP address; going back removes the fixed address
  and DHCP returns; DNS drop-ins replace the router's DNS in
  `resolvectl dns`; the boot unit runs before networkd (no DHCP request on
  a start with a fixed address); avahi answers `alparchive.local` with the
  fixed address; Wi-Fi with a fixed address; the 120 s way back after an
  alpd restart in the waiting time.
