#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Network configuration checks without a VM (ADR 0031, spec block 9):
#   - every DHCP .network file sends the network card's address as the DHCP
#     client ID (ClientIdentifier=mac) and a link-layer DUID for DHCPv6, so
#     the router sees the same client after every restart (the machine ID
#     is new on every start of the read-only image);
#   - avahi-daemon is in the image, started at boot (D-Bus alias, restart
#     on failure), and its configuration answers only for alparchive.local
#     over IPv4, publishes nothing else and has only reviewed settings;
#   - the kernel command line takes the machine ID from the firmware;
#   - systemd-resolved keeps mDNS off (one mDNS stack: avahi);
#   - the firewall lets mDNS in only from the private IPv4 ranges (to the
#     mDNS group, or TTL-255 answers responder to responder on 5353), IGMP
#     only as membership queries, and still parses (nft -c, in a throwaway network namespace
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

gconf=$root/image/mkosi.conf.d/g-network.conf
# The package names listed under Packages= (comments and other keys skipped).
packages=$(awk '
    /^[[:space:]]*#/ { next }
    /^\[/ { on = 0; next }
    /^[A-Za-z]+=/ { on = ($0 ~ /^Packages=/); sub(/^[A-Za-z]+=/, "") }
    on { for (i = 1; i <= NF; i++) print $i }' "$gconf")
check "avahi-daemon is in the image" "avahi-daemon missing from Packages= in $gconf" \
    grep -qx avahi-daemon <<<"$packages"
# Field bug 0.3.3: only "recommended" by curl and tar, so not installed by
# themselves; every download (Wi-Fi driver, updates) stopped without them.
for pkg in ca-certificates bzip2 b43-fwcutter; do
    check "$pkg is in the image" "$pkg missing from Packages= in $gconf" grep -qx "$pkg" <<<"$packages"
done
want=$root/image/units/multi-user.target.wants/avahi-daemon.service
check "avahi-daemon starts at boot" "avahi-daemon is not enabled ($want)" \
    is "$(readlink "$want" || true)" /usr/lib/systemd/system/avahi-daemon.service
alias=$root/image/units/dbus-org.freedesktop.Avahi.service
check "avahi's D-Bus name starts the service (alias)" "missing alias $alias -> avahi-daemon.service" \
    is "$(readlink "$alias" || true)" avahi-daemon.service
dropin=$root/image/units/avahi-daemon.service.d/50-alp.conf
check "avahi restarts after a fault" "$dropin: Restart=on-failure expected" \
    is "$(ini "$dropin" Service Restart 2>/dev/null || true)" on-failure
# Same machine ID on every start (USB adapters without their own address).
cmdline=$(awk '/^[[:space:]]*#/ { next } /^KernelCommandLine=/ { sub(/^KernelCommandLine=/, ""); print }' "$gconf")
check "machine ID from the firmware's system UUID" "KernelCommandLine=systemd.machine_id=firmware missing in $gconf" \
    grep -qw -- 'systemd.machine_id=firmware' <<<"$cmdline"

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
    expect_avahi rlimits rlimit-core 0 "no core files"
    expect_avahi rlimits rlimit-nproc 3 "the daemon and its helper only"
    # Every key in the file must be one of the reviewed ones.
    known=" host-name domain-name use-ipv4 use-ipv6 disallow-other-stacks ratelimit-interval-usec ratelimit-burst check-response-ttl enable-wide-area publish-addresses publish-hinfo publish-workstation publish-domain publish-aaaa-on-ipv4 publish-a-on-ipv6 publish-resolv-conf-dns-servers disable-user-service-publishing enable-reflector rlimit-core rlimit-nproc "
    extra=$(grep -vE '^[[:space:]]*([#;[]|$)' "$avahi" | cut -d= -f1 | tr -d ' ' | while read -r k; do [[ $known == *" $k "* ]] || echo "$k"; done)
    check "avahi: only reviewed settings" "avahi: settings not reviewed: $extra" is "$extra" ""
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

# Active (uncommented) firewall lines, spaces squeezed, that name mDNS's
# port, multicast or IGMP in any form: they must be exactly the reviewed
# three (ADR 0031), nothing broader.
active=$(sed -e 's/#.*//' -e 's/[[:space:]]\+/ /g' -e 's/^ //' -e 's/ $//' "$nft" | grep -v '^$')
mdns=$(grep -iE '5353|igmp|224\.|ff02::fb|mdns' <<<"$active" || true)
# shellcheck disable=SC2016  # $LAN4 is nft's variable, compared literally
expected_mdns='udp dport 5353 ip saddr $LAN4 ip daddr 224.0.0.251 accept
udp sport 5353 udp dport 5353 ip saddr $LAN4 ip ttl 255 fib daddr type local accept
ip daddr { 224.0.0.1, 224.0.0.251 } igmp type membership-query accept'
if [[ $mdns == "$expected_mdns" ]]; then
    ok "firewall: mDNS only from private IPv4 ranges (to the mDNS group, or TTL-255 answers 5353 to 5353), IGMP queries only"
else
    bad "firewall: the mDNS/IGMP rules differ from the reviewed three (ADR 0031): ${mdns:-none}"
fi
# One address may not take all of the web server's connections: the limits
# come before the rules that let 80 and 443 in.
web=$(grep -E 'dport (443|80|\{ 80, 443 \}) ' <<<"$active" || true)
# shellcheck disable=SC2016  # nft's variables, compared literally
expected_web='tcp dport { 80, 443 } ip saddr $LAN4 ct state new add @web4 { ip saddr ct count over 128 } drop
tcp dport { 80, 443 } ip6 saddr $LAN6 ct state new add @web6 { ip6 saddr and ffff:ffff:ffff:ffff:: ct count over 128 } drop
tcp dport 443 ip saddr $LAN4 ct state new accept
tcp dport 443 ip6 saddr $LAN6 ct state new accept
tcp dport 80 ip saddr $LAN4 ct state new accept
tcp dport 80 ip6 saddr $LAN6 ct state new accept'
check "firewall: 80 and 443 from private ranges, at most 128 connections per address" "firewall: the web rules differ from the reviewed six: ${web:-none}" \
    is "$web" "$expected_web"
# Remote access (ADR 0033 §6, §9): the tunnel door is local only, and the
# tunnel's UDP port is open from the home network only, nothing broader.
# Port 8415 as a number of its own (not inside 58415, the Terminal user's uid).
tunnel=$(grep -E '(^|[^0-9])8415([^0-9]|$)' <<<"$active" || true)
# shellcheck disable=SC2016  # $LAN4/$LAN6 are nft's variables, compared literally
expected_tunnel='udp dport 8415 ip saddr $LAN4 accept
udp dport 8415 ip6 saddr $LAN6 accept'
check "firewall: the tunnel's UDP 8415 only from private ranges" "firewall: tunnel rules differ from the reviewed two: ${tunnel:-none}" \
    is "$tunnel" "$expected_tunnel"
# alp-tunnel may open only the tunnel door and the DNS stub on this computer
# (security review B1): exactly these three output lines for its user.
tunnel_out=$(grep -F 'ALP_TUNNEL_UID' <<<"$active" | grep -v '^define' || true)
# shellcheck disable=SC2016  # $ALP_TUNNEL_UID is nft's variable, compared literally
expected_tunnel_out='oifname "lo" meta skuid $ALP_TUNNEL_UID ip daddr 127.0.0.1 tcp dport 8414 accept
oifname "lo" meta skuid $ALP_TUNNEL_UID ip daddr 127.0.0.53 meta l4proto { tcp, udp } th dport 53 accept
oifname "lo" meta skuid $ALP_TUNNEL_UID ct state new counter reject'
check "firewall: alp-tunnel reaches only the tunnel door and the DNS stub locally" \
    "firewall: alp-tunnel's output rules differ from the reviewed three: ${tunnel_out:-none}" \
    is "$tunnel_out" "$expected_tunnel_out"
# The Terminal's limited user and its containers' ids (ADR 0047, security
# review B1) may open only the DNS stub and their own ports 20000-29999 on
# this computer: exactly these three output lines and these defines. Its
# services are reachable on 20000-20099 (TCP and UDP) from private
# home-network addresses only (owner decision 2026-12-18): exactly these
# two input lines.
user_out=$(grep -F 'ALP_USER_' <<<"$active" || true)
# shellcheck disable=SC2016  # $ALP_USER_UIDS/$ALP_USER_PORTS/$LAN4/$LAN6 are nft's variables, compared literally
expected_user_out='define ALP_USER_UIDS = { 58415, 200000-265535 }
define ALP_USER_PORTS = 20000-29999
define ALP_USER_LAN_PORTS = 20000-20099
meta l4proto { tcp, udp } th dport $ALP_USER_LAN_PORTS ip saddr $LAN4 fib daddr type local ct state new accept
meta l4proto { tcp, udp } th dport $ALP_USER_LAN_PORTS ip6 saddr $LAN6 fib daddr type local ct state new accept
oifname "lo" meta skuid $ALP_USER_UIDS ip daddr 127.0.0.53 meta l4proto { tcp, udp } th dport 53 accept
oifname "lo" meta skuid $ALP_USER_UIDS meta l4proto { tcp, udp } th dport $ALP_USER_PORTS accept
oifname "lo" meta skuid $ALP_USER_UIDS ct state new counter reject'
check "firewall: alp-user reaches only the DNS stub and its own ports 20000-29999 locally; 20000-20099 open to the home network only" \
    "firewall: alp-user's rules differ from the reviewed ones: ${user_out:-none}" \
    is "$user_out" "$expected_user_out"
check "firewall: alp-tunnel's uid is 58414" "firewall: ALP_TUNNEL_UID is not 58414" \
    grep -qx 'define ALP_TUNNEL_UID = 58414' <<<"$active"
check "firewall: the tunnel door 8414 is local only" "firewall: 8414 is not in LOCAL_ONLY_TCP" \
    grep -qE '^define LOCAL_ONLY_TCP = \{.* 8414 \}' <<<"$active"
check "firewall: input policy drop" "firewall: policy drop missing" \
    grep -qx 'type filter hook input priority filter; policy drop;' <<<"$active"

# Settings > Network (ADR 0045): the stored settings become networkd runtime
# files before networkd starts, after the stick's state is mounted; the
# fixed-address file sorts before the DHCP files (the first match wins).
unit=$root/image/units/alp-network-config.service
# shellcheck disable=SC2016  # $1 expands in the inner bash -c
check "network settings unit: before networkd, after the state mount" \
    "network settings unit: needs Before=systemd-networkd.service and After=alp-live-state.service" \
    bash -c '[[ $(grep -c "^Before=.*systemd-networkd.service" "$1") == 1 && $(grep -c "^After=alp-live-state.service" "$1") == 1 ]]' _ "$unit"
check "network settings unit: started at boot" "network settings unit: not in sysinit.target.wants" \
    test -L "$root/image/units/sysinit.target.wants/alp-network-config.service"
# shellcheck disable=SC2016  # $1 expands in the inner bash -c
check "network settings unit: a failure does not hold networkd (no Requires/BindsTo)" \
    "network settings unit: networkd must not depend on it" \
    bash -c '! grep -qE "^(Requires|BindsTo|RequiredBy)=" "$1"' _ "$unit"
# networkd applies the first matching file by name: every .network file
# the image ships must sort after the fixed-address file.
early=$(for f in "${files[@]}"; do n=$(basename "$f"); [[ "70-alp-manual.network" < "$n" ]] || echo "$n"; done)
check "fixed-address file sorts before every image .network file" \
    "these image .network files sort before 70-alp-manual.network and would win: $early" \
    test -z "$early"
check "alp-network writes the file name checked here" "crates/alp-network: MANUAL_FILE is not 70-alp-manual.network" \
    grep -q 'pub const MANUAL_FILE: &str = "70-alp-manual.network";' "$root/crates/alp-network/src/lib.rs"

if command -v nft >/dev/null && unshare -rn true 2>/dev/null; then
    if out=$(unshare -rn nft -c -f "$nft" 2>&1); then ok "firewall parses (nft -c)"; else bad "nft -c: $out"; fi
else
    echo "note: nft or unprivileged unshare not available; firewall syntax not checked here"
fi

(( fail == 0 )) || { echo "FAIL: network configuration" >&2; exit 1; }
echo "PASS: network configuration"
