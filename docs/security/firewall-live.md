<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Firewall for ALP-OS Live alpha

File: `image/extra/etc/nftables.conf` (owner: security). Checked with
`unshare -rn nft -c -f image/extra/etc/nftables.conf` (nft 1.1.6 on the dev
VM; the image has nftables 1.1.3 and uses no newer syntax).

## Rules (input policy drop)

1. `lo` accepted.
2. Packets from the network to `127.0.0.0/8` or `::1` dropped (spoofs).
3. TCP 2283, 5432, 6379, 8410, 8411, 8412, 8413 dropped from the network by an
   explicit rule, not only by their 127.0.0.1 bind address. The console API is on
   Unix sockets (ADR 0040); 8411 stays in the list for the Live line's loopback
   listener and is never reachable from the LAN even if a service binds wrongly.
4. Established/related accepted, invalid dropped.
5. ICMP errors, echo, IPv6 neighbour discovery, router adverts, MLD queries
   from the link (needed for IPv6 multicast/mDNS), DHCPv6 from the link.
6. TCP 443 (nginx) only from RFC 1918 (`10/8`, `172.16/12`, `192.168/16`),
   `fc00::/7` and `fe80::/10`. The same for TCP 80. One IPv4
   address may have at most 128 connections open to the two, so that one
   broken or hostile device cannot take all 1024 of nginx's and shut out the
   family; what is over is dropped. In IPv6 the 128 are for the whole home (one
   /64), because a device can make up any number of addresses there; the phones
   use IPv4 (`alparchive.local` is announced on IPv4 only). Limit: a proxied
   connection takes two of the 1024, and a device that takes four or more IPv4
   addresses can still fill nginx.
7. mDNS UDP 5353 for `alparchive.local` (avahi-daemon, ADR 0031), from the
   RFC 1918 ranges only: to the mDNS group 224.0.0.251, or from port 5353
   to port 5353 on one of this computer's own addresses with IP TTL 255
   (direct answers from another responder, how avahi notices a second
   "alparchive"; RFC 6762 section 11: real mDNS answers carry TTL 255). The
   IPv6 line (ff02::fb) stays commented out: avahi runs IPv4 only.
   Departures from spec block 9 ("mDNS from the local link"), both
   narrower: the direct answers above are unicast, not link multicast; and
   only RFC 1918 sources are answered, so a 169.254/16 (link-local) or other
   non-RFC 1918 home network (for example 100.64/10) gets no mDNS answer and
   uses the address.
8. IGMP membership queries only (`igmp type membership-query`) to 224.0.0.1
   and 224.0.0.251. RFC 4541 section 2.1.2 asks snooping switches to
   forward 224.0.0.x traffic such as mDNS on all ports anyway; this is for
   switches and Wi-Fi access points that do not (for example
   multicast-to-unicast), which send it only to members that answer
   queries. IGMP stays on the link.
9. TCP and UDP 20000-20099 (`ALP_USER_LAN_PORTS`, ADR 0047, owner decision
   2026-12-18): the services of the Terminal's limited user `alp-user`
   (and its containers, published by pasta), from the same private ranges
   as 443 only, to this computer's own addresses only (`fib daddr type
   local`: no broadcast). Not from the internet, and not through remote
   access (alp-tunnel may open only the tunnel door, output chain). Its
   other ports 20100-29999 stay loopback only. T-TERM-01 checks it from a
   network namespace behind a veth pair (192.168.77.2 reaches 20000 TCP and
   UDP and pasta's 20002; 20100 and a 100.64.77.2 source do not).

Forward: drop. Output: accept (alpha).

## Notes

- Phones reach the server by its IPv4 address (shown on the screen) or by
  the name `alparchive.local` (mDNS, ADR 0031). A home network with only
  public IPv6 addresses (no ULA) will not reach 443 over IPv6; this is
  intended, and why avahi announces no IPv6 address.
- `flush ruleset` removes every other table. Rootless Podman (pasta) does not
  use nftables, so nothing is lost; if rootful netavark is ever used, change
  to deleting only `table inet alp`.
- 169.254.0.0/16 (cable straight to a laptop, no DHCP) is not allowed; add it
  only if field tests need it.

## Tests (QA, T-IMMICH-03 / T-SEC-FW-01)

- T-NET-01: mDNS query frames put on the guest's wire from the host: from
  192.168.77.2 answered, from 100.64.77.2 not (ADR 0031).
- `tests/ci/check-network.sh`: the mDNS/IGMP rules are exactly the
  reviewed three.

- From the host: 443 answers; 8411, 2283, 5432, 6379, 22 get no answer.
- From a public source address (second tap / netns with e.g. 203.0.113.5):
  443 gets no answer.
- In the guest: `nft list chain inet alp input` shows `policy drop` and the
  local-only rule; its counter rises when the host probes 8411.

## Output: the Terminal's user (2026-11-04)

One output rule: `oifname "lo" meta skuid 58413 ct state new reject`. The
Terminal's shell runs as `alp-term` (uid 58413) and may open no new
connection to this computer itself: loopback and the computer's own network
addresses (both leave through `lo`), IPv4 and IPv6 (`inet` table). The
console API trusts browser headers that any local program can fake, so this
rule is what keeps the shell away from it, Immich, Postgres and Redis
(security review T1, `docs/plans/live-terminal.md`). Answers on the
connection the kiosk opened to ttyd are not new, so the session works.
`alp-terminal.service` refuses to start when the rule is not loaded
(`/usr/lib/alp/alp-term-check`). T-TERM-01 proves it.
