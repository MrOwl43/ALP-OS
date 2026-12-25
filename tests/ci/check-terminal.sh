#!/usr/bin/env bash
# The rules and the inner bash -c scripts are matched literally (SC2016);
# tr maps both '=' and ' ' to new lines (SC2020); has/lacks run via check (SC2329).
# shellcheck disable=SC2016,SC2020,SC2329
# SPDX-License-Identifier: AGPL-3.0-or-later
# The terminals' configuration, without a VM (ADR 0047):
#   - the limited user alp-user: uid 58415, its home on the archive, in no
#     group but its own, no sudoers line for it or any group, no polkit in
#     the image (no pkexec route), root never named in its units;
#   - its Terminal unit and its user manager: read-only system
#     (ProtectSystem=strict, writable only its home and runtime folder),
#     private /tmp, IPC and /dev/shm, no bind() on the ports of this
#     computer's own services (the same rules in both),
#     su, sudo, pkexec, mount and the other set-ID programs hidden in both
#     (the same list), newuidmap/newgidmap not hidden (rootless podman), no
#     setting that would turn on NoNewPrivileges= (it would stop newuidmap
#     too), the one-time start ticket, the shell on the screen's pty;
#   - its containers' ids (/etc/subuid, /etc/subgid) do not overlap the
#     photo service's and are the ones the firewall cuts off from local
#     services, together with uid 58415;
#   - the maintenance terminal: on the screen's pty, the ticket, sudo's own
#     account file (admin on local terminals), the login still on tty2 only.
# What the user can really do (no sudo or su, cannot write /etc or /usr,
# can write its home) is checked in a VM by T-TERM-01.
#
# Usage: tests/ci/check-terminal.sh [repo-root]
set -euo pipefail
root=${1:-$(realpath "$(dirname "$(realpath "$0")")/../..")}
img=$root/image
unit=$img/units/alp-user-shell@.service
mgr=$img/units/user@58415.service.d/50-alp-user.conf
admin=$img/units/alp-admin-shell@.service
sysusers=$img/extra/usr/lib/sysusers.d
nft=$img/extra/etc/nftables.conf
fail=0
ok() { echo "ok:   $1"; }
bad() { echo "FAIL: $1" >&2; fail=1; }
check() { local y=$1 n=$2; shift 2; if "$@"; then ok "$y"; else bad "$n"; fi; }
has() { grep -qxF -- "$2" "$1"; }
lacks() { ! grep -qE -- "$2" "$1"; }
val() { sed -n "s/^$2=//p" "$1"; }

# The user.
check "alp-user is uid/gid 58415 with its home on the archive" "alp-user line wrong" \
    has "$sysusers/alp-user.conf" 'u alp-user 58415:58415 "ALPArchive Terminal user" /var/home/alp-user /bin/bash'
check "alp-user is in no other group" "alp-user is added to a group" \
    lacks <(cat "$sysusers"/*.conf) '^m[[:space:]]+alp-user[[:space:]]'
check "no sudoers line names alp-user or a group" "sudoers names alp-user or a group" \
    lacks <(cat "$img"/extra/etc/sudoers.d/*) '(^|[^[:alnum:]_-])(alp-user|%)'
check "no polkit in the image (no pkexec route)" "polkit is in a package list" \
    lacks <(cat "$img"/mkosi.conf "$img"/mkosi.conf.d/*.conf "$img"/mkosi.profiles/*/mkosi.conf) '^[[:space:]]*(polkitd|pkexec|policykit-1)([[:space:]]|$)'

# Its units.
for f in "$unit" "$mgr"; do
    n=$(basename "$f")
    check "$n: system read-only" "$n: ProtectSystem is not strict" has "$f" 'ProtectSystem=strict'
    check "$n: writable only the home and the runtime folder" "$n: other writable paths: $(val "$f" ReadWritePaths)" \
        has "$f" 'ReadWritePaths=/var/home/alp-user -/run/user/58415'
    check "$n: no setting that turns on NoNewPrivileges (newuidmap)" "$n: a setting implies NoNewPrivileges" \
        lacks "$f" '^(NoNewPrivileges|SystemCallFilter|SystemCallArchitectures|RestrictAddressFamilies|RestrictNamespaces|PrivateDevices|ProtectKernelTunables|ProtectKernelModules|ProtectKernelLogs|ProtectClock|MemoryDenyWriteExecute|RestrictRealtime|RestrictSUIDSGID|DynamicUser|LockPersonality)='
    hidden=$(grep '^InaccessiblePaths=' "$f" | tr '= ' '\n\n' | sed 's/^-//' | grep '^/' | sort)
    # The image's set-ID and file-capability programs (review B2: the
    # packages of both manifests, docs/security/terminal.md), then places.
    for p in /usr/bin/su /usr/bin/sudo /usr/bin/pkexec /usr/bin/mount /usr/bin/umount /usr/bin/passwd \
        /usr/bin/chsh /usr/bin/chfn /usr/bin/newgrp /usr/bin/gpasswd /usr/bin/fusermount3 /usr/sbin/unix_chkpwd \
        /usr/lib/dbus-1.0/dbus-daemon-launch-helper /var/lib/alp /var/lib/alp-index /var/lib/alp-pool \
        /var/lib/immich /var/lib/alp-store /run/alp /var/home/admin /dev/mqueue \
        /usr/bin/sudoedit /usr/bin/chage /usr/bin/expiry /usr/bin/ntfs-3g \
        /usr/lib/x86_64-linux-gnu/gstreamer1.0/gstreamer-1.0/gst-ptp-helper; do
        grep -qxF "$p" <<<"$hidden" || bad "$n: $p is not hidden"
    done
    check "$n: private /tmp, IPC and a 64 MB /dev/shm; no message queues" "$n: /tmp, IPC, /dev/shm or /dev/mqueue not private" \
        bash -c 'grep -qx "PrivateTmp=yes" "$1" && grep -qx "PrivateIPC=yes" "$1" && grep -qx "TemporaryFileSystem=/dev/shm:mode=1777,size=64M,nosuid,nodev,noexec" "$1" && grep -qx "InaccessiblePaths=-/dev/mqueue" "$1"' _ "$f"
    check "$n: no bind() on the system's own ports (2283, 8410-8414, udp 5353, 8415)" "$n: SocketBindDeny= wrong" \
        bash -c 'diff -q <(grep "^SocketBind" "$1") <(printf "SocketBindDeny=%s\n" tcp:2283 tcp:8410-8414 udp:5353 udp:8415)' _ "$f"
    # Every port above 1023 the home network may reach (input chain) is one
    # the user cannot bind, except its own 20000-20099 (below).
    open_udp=$(sed -n '/chain input/,/^    }/p' "$nft" | grep -oE 'udp dport [0-9]+' | awk '$3 >= 1024 {print $3}' | sort -u)
    [[ $open_udp == *5353* && $open_udp == *8415* ]] || bad "$n: the input chain's UDP ports were not found"
    while read -r port; do
        has "$f" "SocketBindDeny=udp:$port" || bad "$n: udp $port is open to the home network and not denied"
    done <<<"$open_udp"
    for p in /usr/bin/newuidmap /usr/bin/newgidmap /var/home/alp-user; do
        grep -qxF "$p" <<<"$hidden" && bad "$n: $p is hidden (rootless podman needs it)"
    done
    ok "$n: set-ID programs and private places hidden, newuidmap/newgidmap kept"
done
check "the Terminal and the user manager hide the same set-ID programs" "the hidden lists differ" \
    diff -q <(grep '^InaccessiblePaths=' "$unit") <(grep '^InaccessiblePaths=' "$mgr")
check "the Terminal runs as alp-user on the screen's pty" "User= or TTYPath= wrong" \
    bash -c 'grep -qx "User=alp-user" "$1" && grep -qx "TTYPath=/dev/pts/%i" "$1" && grep -qx "Type=exec" "$1"' _ "$unit"
check "the Terminal starts only with alpd's ticket" "no start ticket" has "$unit" 'ExecStartPre=+/usr/bin/rm /run/alp/user-shell.ok'
check "the Terminal and the manager need the archive home" "no mount condition" \
    bash -c 'grep -qx "ConditionPathIsMountPoint=/var/home/alp-user" "$1" && grep -qx "ConditionPathIsMountPoint=/var/home/alp-user" "$2"' _ "$unit" "$mgr"
check "the Terminal is never started at boot" "the Terminal has an [Install] section" lacks "$unit" '^\[Install\]'
check "the user's settings are written as the user (not with +)" "alp-user-prepare runs privileged" \
    bash -c 'grep -qx "ExecStartPre=/usr/lib/alp/alp-user-prepare" "$1" && grep -qx "ExecStartPre=/usr/lib/alp/alp-user-prepare" "$2"' _ "$unit" "$mgr"
check "alpd never runs alp-user-prepare itself (review S3)" "userhome.rs runs alp-user-prepare or setpriv" \
    lacks "$root/crates/alp-live/src/userhome.rs" '"(setpriv|/usr/lib/alp/alp-user-prepare)"'
check "the Terminal and the user manager have the same bind rules" "the SocketBind lines differ" \
    diff -q <(grep '^SocketBind' "$unit") <(grep '^SocketBind' "$mgr")
for f in "$unit" "$admin"; do
    n=$(basename "$f")
    check "$n: the pty is checked again, after the ticket and before the shell (review S1)" "$n: no alp-pty-check step" \
        bash -c 'grep "^ExecStartPre=" "$1" | head -2 | diff -q - <(printf "%s\n" "ExecStartPre=+/usr/bin/rm $2" "ExecStartPre=+/usr/lib/alp/alp-pty-check %i")' _ "$f" \
        "$( [ "$f" = "$admin" ] && echo /run/alp/admin-shell.ok || echo /run/alp/user-shell.ok)"
done

# Its containers' ids and the firewall.
range_of() { awk -F: -v u="$2" '$1==u {print $2, $2+$3-1}' "$1"; }
for f in subuid subgid; do
    read -r a_lo a_hi < <(range_of "$img/extra/etc/$f" alp-user) || true
    read -r i_lo i_hi < <(range_of "$img/extra/etc/$f" immich) || true
    if [[ -z ${a_lo:-} || -z ${i_lo:-} ]]; then
        bad "/etc/$f: alp-user or immich missing"
    elif (( a_lo <= i_hi && i_lo <= a_hi )) || (( a_lo <= 58415 && 58415 <= a_hi )); then
        bad "/etc/$f: alp-user's ids $a_lo-$a_hi overlap"
    else
        ok "/etc/$f: alp-user $a_lo-$a_hi, apart from immich $i_lo-$i_hi"
    fi
done
read -r a_lo a_hi < <(range_of "$img/extra/etc/subuid" alp-user)
check "the firewall names uid 58415 and its ids $a_lo-$a_hi" "ALP_USER_UIDS does not match /etc/subuid" \
    has "$nft" "define ALP_USER_UIDS = { 58415, $a_lo-$a_hi }"
check "the firewall refuses its new connections to this computer" "no reject rule for alp-user" \
    has "$nft" '        oifname "lo" meta skuid $ALP_USER_UIDS ct state new counter reject'
check "its own loopback ports are outside every local-only service" "ALP_USER_PORTS overlap a local service" \
    bash -c 'grep -qx "define ALP_USER_PORTS = 20000-29999" "$1" && ! grep "^define LOCAL_ONLY_TCP" "$1" | grep -qE "\b2[0-9]{4}\b"' _ "$nft"
# Owner decision 2026-12-18: 20000-20099 (TCP and UDP) reach its services
# from private home-network addresses only; the rest of its ports stays
# loopback only. The user may bind them (no SocketBindDeny= covers them).
check "its services are open to the home network on 20000-20099 only, from private ranges" \
    "ALP_USER_LAN_PORTS or its input rules wrong" \
    bash -c 'grep -qx "define ALP_USER_LAN_PORTS = 20000-20099" "$1" &&
        [[ $(grep -c "th dport \$ALP_USER_LAN_PORTS" "$1") == 2 ]] &&
        grep -qxF "        meta l4proto { tcp, udp } th dport \$ALP_USER_LAN_PORTS ip saddr \$LAN4 fib daddr type local ct state new accept" "$1" &&
        grep -qxF "        meta l4proto { tcp, udp } th dport \$ALP_USER_LAN_PORTS ip6 saddr \$LAN6 fib daddr type local ct state new accept" "$1" &&
        ! grep "^SocketBind" "$2" | grep -qE ":2[0-9]{4}"' _ "$nft" "$unit"

# The maintenance terminal.
check "the maintenance terminal runs on the screen's pty, with the ticket" "admin unit wrong" \
    bash -c 'grep -qx "TTYPath=/dev/pts/%i" "$1" && grep -qx "ExecStartPre=+/usr/bin/rm /run/alp/admin-shell.ok" "$1" && grep -qx "User=admin" "$1" && grep -qx "Type=exec" "$1"' _ "$admin"
check "no unit on tty3 is left" "alp-admin-shell.service still exists" test ! -e "$img/units/alp-admin-shell.service"
# Ctrl+Alt+F2 (ADR 0047, owner decision 2026-12-18): cage must pass the key
# to the screen (no -s: its own switch is refused by logind without polkit),
# and the screen asks alpd for tty2, where admin may log in.
scr=$img/mkosi.profiles/installed/extra/usr/lib/systemd/system/alp-screen.service
check "cage passes Ctrl+Alt+F2 to the screen (no -s), which asks alpd for tty2" "cage -s or the tty2 route is missing" \
    bash -c 'grep -qx "ExecStart=/usr/bin/env XDG_RUNTIME_DIR=/run/alp-kiosk LD_PRELOAD=/usr/lib/alp/libalp-scroll.so:/usr/lib/alp/libalp-dialogs.so /usr/bin/cage -d -- /usr/lib/alp/alp-screen" "$1" &&
        grep -q "\"live/console/tty2\"" "$2" && grep -q "\"2\"," "$3" && grep -qx "+:admin:tty2" "$4"' _ \
    "$scr" "$root/crates/alp-screen/src/main.rs" "$root/crates/alp-core/src/live_api.rs" "$img/extra/etc/security/access.conf"
check "sudo checks its own account file" "pam.d/sudo does not use access-sudo.conf" \
    has "$img/extra/etc/pam.d/sudo" 'account  required   pam_access.so accessfile=/etc/security/access-sudo.conf'
check "sudo: admin on local terminals only" "access-sudo.conf wrong" \
    bash -c 'grep -v "^#" "$1" | grep -v "^$" | diff -q - <(printf "+:admin:LOCAL\n-:ALL:ALL\n")' _ "$img/extra/etc/security/access-sudo.conf"
check "login: admin on tty2 only" "access.conf wrong" \
    bash -c 'grep -v "^#" "$1" | grep -v "^$" | diff -q - <(printf "+:admin:tty2\n-:ALL:ALL\n")' _ "$img/extra/etc/security/access.conf"

exit "$fail"
