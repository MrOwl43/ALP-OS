#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Network configuration checks without a VM (ADR 0031, spec block 9):
#   - every DHCP .network file sends the network card's address as the DHCP
#     client ID (ClientIdentifier=mac) and a link-layer DUID for DHCPv6, so
#     the router sees the same client after every restart (the machine ID
#     is new on every start of the read-only image);
#   - avahi-daemon is in the image, started at boot, and its configuration
#     answers only for alparchive.local over IPv4 and publishes nothing else;
#   - systemd-resolved keeps mDNS off (one mDNS stack: avahi);
#   - the firewall lets mDNS in only from the private IPv4 ranges (to the
#     mDNS group, or responder to responder on 5353), and still parses (nft -c, in a throwaway network namespace
#     when unshare and nft are available).
#
# Usage: tests/ci/check-network.sh [repo-root]
set -euo pipefail
root=${1:-$(realpath "$(dirname "$(realpath "$0")")/../..")}
net=$root/image/extra/usr/lib/systemd/network
avahi=$root/image/extra/etc/avahi/avahi-daemon.conf
nft=$root/image/extra/etc/nftables.conf
fail=0
ok() { echo "ok:   $1"; }
bad() { echo "FAIL: $1" >&2; fail=1; }
# check <ok text> <fail text> <command...>
check() { local y=$1 n=$2; shift 2; if "$@"; then ok "$y"; else bad "$n"; fi; }
is() { [[ $1 == "$2" ]]; }

# Value of KEY in [SECTION] of an INI-style file (last one wins, as in systemd).
ini() { # file section key
    awk -v s="[$2]" -v k="$3" '
        /^[[:space:]]*[#;]/ { next }
        /^[[:space:]]*\[/ { cur = $0; gsub(/[[:space:]]/, "", cur); next }
        cur == s {
            line = $0; sub(/^[[:space:]]*/, "", line)
            if (index(line, k "=") == 1) { v = substr(line, length(k) + 2); sub(/[[:space:]]+$/, "", v) }
        }
        END { print v }' "$1"
}

files=("$net"/*.network)
[[ -e ${files[0]} ]] || { bad "no .network files in $net"; exit 1; }
for f in "${files[@]}"; do
    n=$(basename "$f")
    [[ $(ini "$f" Network DHCP) =~ ^(yes|ipv4|true)$ ]] || continue
    check "$n: DHCPv4 client ID is the network card's address" \
        "$n: [DHCPv4] ClientIdentifier=mac missing (the default DUID changes with every start)" \
        is "$(ini "$f" DHCPv4 ClientIdentifier)" mac
    check "$n: DHCPv6 DUID is the network card's address" "$n: [DHCPv6] DUIDType=link-layer missing" \
        is "$(ini "$f" DHCPv6 DUIDType)" link-layer
    [[ $(ini "$f" DHCPv4 Anonymize) != yes ]] || bad "$n: Anonymize=yes would hide the client ID"
done

check "avahi-daemon is in the image" "avahi-daemon missing from image/mkosi.conf.d/g-network.conf" \
    grep -qE '^[[:space:]]+avahi-daemon[[:space:]]*$' "$root/image/mkosi.conf.d/g-network.conf"
want=$root/image/units/multi-user.target.wants/avahi-daemon.service
check "avahi-daemon starts at boot" "avahi-daemon is not enabled ($want)" \
    is "$(readlink "$want" || true)" /usr/lib/systemd/system/avahi-daemon.service

if [[ -f $avahi ]]; then
    expect_avahi() { # section key value why
        check "avahi: $2=$3 ($4)" "avahi: [$1] $2=$3 expected ($4)" is "$(ini "$avahi" "$1" "$2")" "$3"
    }
    expect_avahi server host-name alparchive "the name the certificate carries"
    expect_avahi server use-ipv4 yes "phones reach the server over IPv4"
    expect_avahi server use-ipv6 no "the firewall takes 443 over IPv6 only from local ranges"
    expect_avahi server disallow-other-stacks yes "one mDNS stack"
    expect_avahi wide-area enable-wide-area no "no DNS-SD over unicast DNS"
    expect_avahi publish disable-user-service-publishing yes "programs cannot announce services"
    expect_avahi publish publish-addresses yes "alparchive.local answers with the address"
    expect_avahi publish publish-hinfo no "no system details on the network"
    expect_avahi publish publish-workstation no "no workstation service"
    expect_avahi publish publish-domain no "no browse domain"
    expect_avahi publish publish-aaaa-on-ipv4 no "IPv4 addresses only"
    expect_avahi reflector enable-reflector no "never repeat other networks' mDNS"
else
    bad "missing $avahi"
fi
services=$root/image/extra/etc/avahi/services
if [[ -d $services ]] && [[ -n $(ls -A "$services") ]]; then
    bad "avahi announces services: $(ls "$services")"
else
    ok "avahi announces no services"
fi

check "systemd-resolved keeps mDNS off" "systemd-resolved must keep MulticastDNS=no (avahi answers)" \
    is "$(ini "$root/image/extra/etc/systemd/resolved.conf.d/10-alp.conf" Resolve MulticastDNS)" no

# Active (uncommented) firewall lines about mDNS.
mdns=$(grep -vE '^[[:space:]]*#' "$nft" | grep -E 'dport 5353' || true)
# shellcheck disable=SC2016  # $LAN4 is nft's variable, compared literally
expected_mdns='        udp dport 5353 ip saddr $LAN4 ip daddr 224.0.0.251 accept
        udp sport 5353 udp dport 5353 ip saddr $LAN4 fib daddr type local accept'
if [[ $mdns == "$expected_mdns" ]]; then
    ok "firewall: mDNS only from private IPv4 ranges (to the mDNS group, or 5353 to 5353 to this computer)"
else
    bad "firewall: the mDNS rules differ from the reviewed two (ADR 0031): ${mdns:-none}"
fi
active=$(grep -vE '^[[:space:]]*#' "$nft")
check "firewall: IGMP queries for the mDNS group are answered" "firewall: IGMP query rule missing" \
    grep -qE '^[[:space:]]*ip protocol igmp ip daddr \{ 224\.0\.0\.1, 224\.0\.0\.251 \} accept' <<<"$active"
check "firewall: input policy drop" "firewall: policy drop missing" grep -qE 'policy drop' <<<"$active"

if command -v nft >/dev/null && unshare -rn true 2>/dev/null; then
    if out=$(unshare -rn nft -c -f "$nft" 2>&1); then ok "firewall parses (nft -c)"; else bad "nft -c: $out"; fi
else
    echo "note: nft or unprivileged unshare not available; firewall syntax not checked here"
fi

(( fail == 0 )) || { echo "FAIL: network configuration" >&2; exit 1; }
echo "PASS: network configuration"
