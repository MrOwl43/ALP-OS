#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-NET-01: alparchive.local on the wire (ADR 0031, spec block 9: mDNS only
# from the home network). The guest gets a second network card whose
# frames QEMU carries over UDP to this script (-netdev dgram), so the host
# can put real mDNS query frames on the guest's wire with any source
# address, without root or a tap device (tests/lib/mdns-probe.py).
# The guest card gets 192.168.77.1/24 and 100.64.77.1/24 (so both sources
# have a route and only the firewall decides). Passes when:
#   - a query for alparchive.local from 100.64.77.2 (not a home-network
#     range) gets no answer;
#   - the same query from 192.168.77.2 gets an mDNS answer with an A record.
#
# Usage: tests/vm/t-net-01.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
image=${1:?usage: t-net-01.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }

# Two free UDP ports on 127.0.0.1: the guest card's end (QEMU) and ours.
read -r qemu_port host_port < <(python3 -Ic '
import socket
s = [socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in range(2)]
for x in s: x.bind(("127.0.0.1", 0))
print(*(x.getsockname()[1] for x in s))')
lan_mac=52:54:00:00:31:02
args="-nic user,restrict=on,model=virtio-net-pci"
args+=" -netdev dgram,id=lan,local.type=inet,local.host=127.0.0.1,local.port=$qemu_port,remote.type=inet,remote.host=127.0.0.1,remote.port=$host_port"
args+=" -device virtio-net-pci,netdev=lan,mac=$lan_mac"

# shellcheck disable=SC2016  # the $... must reach the guest literally
probe='-/usr/bin/sh -c "for d in /sys/class/net/*; do grep -qx '"$lan_mac"' $d/address && n=${d##*/}; done; ip addr add 192.168.77.1/24 dev $n; ip addr add 100.64.77.1/24 dev $n; echo LAN-DEV=$n"
-/usr/bin/sh -c "echo AVAHI=$(systemctl is-active avahi-daemon.service)"
/bin/sleep 10'

# shellcheck disable=SC2329  # runs as ALP_HOST_HOOK (exported)
ask() {
    local rc=0
    if python3 -I "$here/../lib/mdns-probe.py" "$host_port" "$qemu_port" 100.64.77.2 alparchive.local 8; then
        echo "FAIL: alparchive.local answered a query from 100.64.77.2 (outside the home-network ranges)" >&2; rc=1
    else
        echo "ok:   no answer to a query from 100.64.77.2"
    fi
    if python3 -I "$here/../lib/mdns-probe.py" "$host_port" "$qemu_port" 192.168.77.2 alparchive.local 10; then
        echo "ok:   alparchive.local answered a query from 192.168.77.2"
    else
        echo "FAIL: no mDNS answer to a query from 192.168.77.2" >&2; rc=1
    fi
    return "$rc"
}
export -f ask
export here host_port qemu_port

status=0
out=$(ALP_PROBE="$probe" ALP_PROBE_DELAY=5 ALP_HOST_HOOK=ask ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 300 2>&1) || status=$?
echo "$out"
grep -q '^AVAHI=active' <<<"$out" || echo "note: avahi was not active when the probe ran" >&2
(( status == 0 )) || { echo "FAIL: T-NET-01" >&2; exit 1; }
echo "PASS: T-NET-01"
