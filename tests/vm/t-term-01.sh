#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-TERM-01 (Live UI stage F, server and system side): the Terminal
# (docs/plans/live-terminal.md revision 2; Security and Network Expert
# review T1-T6 and the round-2 build notes).
#
# Guest, through the console API:
#   the feature `terminal`; ttyd's version (VERIFY); no cron or at, no
#     lingering user manager for alp-term;
#   terminal/start: a wrong password is 403 and counts; the right one gives
#     http://127.0.0.1:8413/<32 hex>/; a second start is 409; the state says
#     running and never holds the address; the session file is gone; the
#     address is not in the journal or /var/log; ttyd runs as alp-term and
#     listens on 127.0.0.1 only; another path, or /, answers 404;
#   WebSocket (when this curl speaks it): another origin is refused; one
#     client is held, a second is refused; when the client leaves, the
#     session ends by itself (--once);
#   console/lock ends a session and leaves no alp-term process; the old
#     address answers nothing; terminal/stop ends one and answers 200 again
#     when none runs;
#   the maintenance terminal (ADR 0043, ADR 0047), on a pty made the way
#     the screen's terminal window makes it (a test helper as the screen's
#     user alp-kiosk holds the pty and types into it): before any password
#     it is 409 admin_shell.no_password; a start without the pty is 400; a
#     pty that is not the screen user's, or none, is 400 and starts
#     nothing; a wrong password is 403 and starts nothing; the right one
#     runs bash as admin on that pty; a second start is 409; the state says
#     running; alpd records the start and end; sudo works there with the
#     password typed in the window, and the password is not in the
#     journal; console/lock ends it and the window's side sees the end;
#     with "Lock after" 60 s, typing keeps it open past 60 s, `exit` ends
#     it, and no typing ends it; restarting alpd ends it and does not start
#     it again; every opening and closing is a line in
#     /var/lib/alp/live/admin-shell.log (root 0600, UTC time and reason,
#     never the password);
#   a pty the limited user made (uid 58415) is refused by alpd (400) and,
#     handed to alp-kiosk with a ticket in place, by each unit's own
#     re-check (alp-pty-check, review S1);
#   the Settings terminal's limited user (ADR 0047): without its home on
#     the archive it is 409 user_shell.no_archive; with a stand-in home (a
#     tmpfs owned by 58415 at /var/home/alp-user, test only: the Live image
#     has no pool; alpd's own bind and unbind run in T-SCREEN-02) the user's
#     manager starts and its first step writes storage.conf as the user; no
#     other program listens on 20000-29999; it starts on the helper's pty
#     only with alpd's ticket; the same probe (user-shell probe below) runs
#     typed into the real session and inside the user manager
#     (systemd-run --user) and proves: uid 58415 in no other group, no
#     capabilities, no sudo, su or pkexec route, no set-ID file on any
#     file system and no file capability but newuidmap and newgidmap (B2),
#     /etc, /usr, /var and /boot not writable, the stick's state, the
#     index, the archive, Immich, /run/alp, admin's home and /dev/mqueue
#     not readable, its home writable, private /tmp, IPC and 64 MB
#     /dev/shm (S5), no bind on 2283 (also [::1] and as a container's
#     user), 8410-8414, udp 5353 and 8415 but on its own 20000 (B1), no
#     connection to local services, this computer's address, 8412, 8414
#     or UDP 5353/8415, also not as a container's user, podman's store in
#     its home and its container ids 200000-265535; pasta under the
#     manager cannot publish 127.0.0.1:2283 but can publish 20001;
#     console/lock ends it; from a stand-in home network (a network
#     namespace behind a veth pair, so the input chain decides; owner
#     decision 2026-12-18) the user's own TCP and UDP services on 20000
#     and a port pasta publishes on all addresses (20002) answer from
#     192.168.77.2, while 20100 (loopback only) and 20000 from 100.64.77.2
#     (not a private address) do not; no process of the user is left after
#     its manager stops;
#   five wrong passwords lock terminal/start and sign-in alike (429).
# Guest, inside the unit's own sandbox (its ExecStart swapped for a probe
# by a drop-in in /run, everything else unchanged):
#   uid 58413 in no other group; new connections to 8411 (with faked
#   browser headers), 8410, 8412, 2283, 5432, 6379, [::1]:8411 and this
#   computer's own address on 80 and 443 all fail, and the firewall rule
#   counts them (T1); /run/alp, /run/podman, /run/dbus, the stick's state,
#   the index, the archive and Immich cannot be read; other users'
#   processes are hidden; the system is read-only; no user namespaces; the
#   log page is readable (T6); only ttyd's port 8413 can be bound; a
#   command line typed in the real shell is
#   in the journal (T4) and TMOUT is 600 and read-only.
# Guest, whole system: no abstract unix listener outside an empty
#   allowlist (review R1: the sandbox does not hide them).
#
# Usage: tests/vm/t-term-01.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
# shellcheck disable=SC1091
. "$here/../lib/qa.sh"
image=${1:?usage: t-term-01.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }

work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-term-01.XXXXXX)
trap 'rm -rf "$work"' EXIT
pw=alpha-test-password-1
export ALP_OVERLAY="$work/stick.qcow2"

# Runs as alp-term in the unit's sandbox. Its lines go to the journal of
# alp-terminal.service, each with the marker TP-PROBE.
read -r -d '' probe <<'PROBE' || true
M=TP-PROBE
ok() { echo "$M ok:   $1"; }
bad() { echo "$M FAIL: $1"; }
[ "$(id -u)" = 58413 ] && ok "runs as uid 58413" || bad "runs as uid $(id -u)"
[ "$(id -G)" = 58413 ] && ok "in no group but its own" || bad "groups: $(id -G)"
lan_t=
[ -n "$ALP_LAN" ] && lan_t="$ALP_LAN:80 $ALP_LAN:443"
# shellcheck disable=SC2086 # lan_t is a list of words
for t in 127.0.0.1:8411 127.0.0.1:8410 127.0.0.1:8412 127.0.0.1:2283 127.0.0.1:5432 127.0.0.1:6379 "[::1]:8411" $lan_t; do
  curl -s -m 5 -o /dev/null -H 'Host: 127.0.0.1:8411' -H 'Origin: http://127.0.0.1:8411' \
    -H 'Sec-Fetch-Site: same-origin' "http://$t/api/v1/live/state"
  rc=$?
  [ "$rc" != 0 ] && ok "no connection to $t (curl $rc)" || bad "reached $t"
done
for p in /run/alp /run/alp/media /run/podman /run/dbus /run/user /var/lib/alp /var/lib/alp-index /var/lib/alp-pool /var/lib/immich /var/log/journal; do
  ls "$p" >/dev/null 2>&1 && bad "can read $p" || ok "cannot read $p"
done
[ -e /proc/1 ] && bad "sees process 1 (root)" || ok "other users' processes are hidden"
touch /etc/alp-term-x 2>/dev/null && bad "can write /etc" || ok "the system is read-only"
touch /tmp/alp-term-x && ok "own /tmp is writable" || bad "no /tmp"
unshare -U true 2>/dev/null && bad "can make a user namespace" || ok "no new namespaces"
# SocketBindAllow=tcp:8413, SocketBindDeny=any (security review 2026-11-04).
if command -v perl >/dev/null; then
  b() { perl -MIO::Socket::INET -e 'exit(IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => $ARGV[0], Proto => $ARGV[1], ($ARGV[1] eq "tcp" ? (Listen => 1) : ())) ? 0 : 1)' "$1" "$2" 2>/dev/null; }
  b 8499 tcp && bad "can listen on tcp 8499" || ok "cannot listen on tcp 8499"
  b 8499 udp && bad "can bind udp 8499" || ok "cannot bind udp 8499"
  b 8413 tcp && ok "can bind ttyd's port 8413" || bad "cannot bind ttyd's port 8413"
  b 0 tcp && echo "$M note: a random free port can still be bound (port 0, not filtered by systemd)"
else
  bad "no perl to test SocketBind"
fi
{ touch /run/alp-terminal/x || echo x >>/run/alp-terminal/logs.txt; } 2>/dev/null && bad "can write the log page" || ok "cannot write the log page"
head -1 /run/alp-terminal/logs.txt 2>/dev/null | grep -q 'ALPArchive boot log' && ok "log page readable (T6)" || bad "no log page"
out=$(printf 'echo "t=$TMOUT"\nTMOUT=0\necho cmd-TP-PROBE-typed\nexit\n' | /usr/lib/alp/alp-term-shell 2>&1)
echo "$out" | grep -qx 't=600' && ok "TMOUT is 600" || bad "TMOUT: $out"
echo "$out" | grep -q 'TMOUT: readonly' && ok "TMOUT is read-only" || bad "TMOUT can be changed"
echo "$M END"
PROBE
probe_b64=$(base64 -w0 <<<"$probe")

# Test helper, run as the screen's user alp-kiosk: makes a pty the way the
# screen's terminal window does (VTE: /dev/ptmx, unlocked), writes its
# number to DIR/n, holds the other end until DIR/release exists, copies
# what the shell writes to DIR/out, types what is written to the FIFO
# DIR/in, and writes DIR/eof when the shell's side ended.
read -r -d '' ptyd <<'PTYD' || true
use strict; use warnings; use Fcntl; use POSIX qw(mkfifo); use IO::Handle;
my $d = shift;
sysopen(my $m, "/dev/ptmx", O_RDWR | O_NOCTTY) or die "ptmx: $!";
# A variable, not a constant: perl writes the ioctl buffer back.
my $u = pack("i", 0);
ioctl($m, 0x40045431, $u) or die "unlockpt: $!";
my $b = pack("I", 0);
ioctl($m, 0x80045430, $b) or die "ptsname: $!";
my $n = unpack("I", $b);
sysopen(my $s, "/dev/pts/$n", O_RDWR | O_NOCTTY) or die "pts: $!";
mkfifo("$d/in", 0600) or die "fifo: $!";
sysopen(my $in, "$d/in", O_RDWR) or die "in: $!";
open(my $out, ">>", "$d/out") or die "out: $!";
$out->autoflush(1);
open(my $nf, ">", "$d/n.tmp") or die; print $nf "$n\n"; close $nf; rename("$d/n.tmp", "$d/n");
while (1) {
    if ($s && -e "$d/release") { close $s; undef $s; }
    my $r = ''; vec($r, fileno($m), 1) = 1; vec($r, fileno($in), 1) = 1;
    my $ro = $r;
    next if select($ro, undef, undef, 0.5) <= 0;
    if (vec($ro, fileno($m), 1)) {
        my $k = sysread($m, my $buf, 4096);
        if (!$k) { open(my $e, ">", "$d/eof"); close $e; exit 0; }
        print $out $buf;
    }
    if (vec($ro, fileno($in), 1)) {
        my $k = sysread($in, my $buf, 4096);
        syswrite($m, $buf) if $k;
    }
}
PTYD
ptyd_b64=$(base64 -w0 <<<"$ptyd")

# Typed into the limited user's real Terminal session (ADR 0047); its lines
# go to $HOME/probe.out, each with the marker UP.
read -r -d '' uprobe <<'UPROBE' || true
# Usage: tt-uprobe.sh shell|mgr [this computer's address]
M=UP
ctx=${1:-shell} lan=${2:-}
ok() { echo "$M ok:   $1"; }
bad() { echo "$M FAIL: $1"; }
note() { echo "$M note: $1"; }
[ "$(id -u)" = 58415 ] && ok "runs as uid 58415" || bad "runs as uid $(id -u)"
[ "$(id -G)" = 58415 ] && ok "in no group but its own" || bad "groups: $(id -G)"
[ "$(awk '/^CapEff/ {print $2}' /proc/self/status)" = 0000000000000000 ] && ok "no capabilities" || bad "capabilities: $(grep ^Cap /proc/self/status | tr '\n' ' ')"
note "NoNewPrivs=$(awk '/^NoNewPrivs/ {print $2}' /proc/self/status) (0: newuidmap can work)"
sudo -n true </dev/null >/dev/null 2>&1 && bad "sudo works" || ok "no sudo"
su -c true root </dev/null >/dev/null 2>&1 && bad "su works" || ok "no su"
pkexec true </dev/null >/dev/null 2>&1 && bad "pkexec works" || ok "no pkexec"
for t in /usr/bin/su /usr/bin/sudo /usr/bin/mount; do
  [ -x "$t" ] && bad "$t can be run" || ok "$t cannot be run"
done
# Every set-user-ID or set-group-ID file on every file system that honours
# them (review B2): only newuidmap and newgidmap may be left. A hidden
# program shows as an empty file with no rights, so it is not listed.
mnts=$(awk '$4 !~ /(^|,)nosuid(,|$)/ && $3 !~ /^(proc|sysfs|cgroup2?|devpts|mqueue|debugfs|tracefs|securityfs|pstore|bpf|configfs|fusectl|efivarfs|autofs|binfmt_misc|hugetlbfs|nsfs)$/ {print $2}' /proc/self/mounts | sort -u)
echo "$M at: set-ID search"
left=$(for m in $mnts; do timeout 60 find "$m" -xdev -type f -perm /6000 2>/dev/null; done | sort -u | tr '\n' ' ')
[ "$left" = "/usr/bin/newgidmap /usr/bin/newuidmap " ] && ok "set-ID files left: newgidmap, newuidmap only" || bad "set-ID files left: $left"
# Programs with file capabilities: the same rule.
if command -v getcap >/dev/null; then
  echo "$M at: getcap"
  caps=$(timeout 90 getcap -r /usr /etc /opt 2>/dev/null | grep -vE '^/usr/bin/new[ug]idmap ' | tr '\n' ';')
  [ -z "$caps" ] && ok "no program with file capabilities (but newuidmap/newgidmap)" || bad "file capabilities left: $caps"
else
  bad "no getcap to look for file capabilities"
fi
for d in /etc /etc/sudoers.d /usr /usr/bin /usr/lib/systemd/system /var /var/lib /var/home /boot; do
  if ( : >"$d/.alp-user-probe" ) 2>/dev/null; then bad "can write $d"; rm -f "$d/.alp-user-probe"; else ok "cannot write $d"; fi
done
for p in /var/lib/alp /var/lib/alp-index /var/lib/alp-pool /var/lib/immich /var/lib/alp-store /run/alp /var/home/admin /root /var/log/journal /dev/mqueue; do
  ls "$p" >/dev/null 2>&1 && bad "can read $p" || ok "cannot read $p"
done
cat /etc/shadow >/dev/null 2>&1 && bad "can read /etc/shadow" || ok "cannot read /etc/shadow"
( : >"$HOME/probe-write-$ctx" ) 2>/dev/null && [ -f "$HOME/probe-write-$ctx" ] && ok "can write its home" || bad "cannot write its home"
mkdir -p "$HOME/probe-dir-$ctx/sub" 2>/dev/null && ok "can make folders in its home" || bad "cannot make folders in its home"
[ -f "$HOME/.config/containers/storage.conf" ] && ok "its own containers storage.conf" || bad "no storage.conf in its home"
# Private /tmp, shared memory and message queues (review S5); the guest
# checks the marker file is not in the system's /tmp and the IPC id.
( : >"/tmp/tt-tmp-$ctx" ) 2>/dev/null && ok "its /tmp is writable" || bad "its /tmp is not writable"
shm=$(df -k --output=size /dev/shm 2>/dev/null | tail -1 | tr -d ' ')
[ "$(stat -f -c %T /dev/shm 2>/dev/null)" = tmpfs ] && [ "$shm" = 65536 ] && ok "its own /dev/shm of 64 MB" || bad "/dev/shm: $(stat -f -c %T /dev/shm 2>&1) ${shm}k"
( : >/dev/shm/tt-shm ) 2>/dev/null && ok "its /dev/shm is writable" || bad "its /dev/shm is not writable"
echo "$M ipc $(readlink /proc/self/ns/ipc)"
# Binding the ports of the computer's own services (review B1): refused by
# systemd's rule (EPERM), in every network namespace. 127.0.0.2 for the
# ports nginx holds on 127.0.0.1, so "in use" cannot pass for refused.
b() {
  # shellcheck disable=SC2016 # perl code
  timeout 10 perl -MSocket=:DEFAULT,inet_pton,pack_sockaddr_in6 -MErrno -e '
    my ($a, $p, $t) = @ARGV;
    my $six = $a =~ /:/;
    socket(my $s, $six ? AF_INET6 : AF_INET, $t eq "tcp" ? SOCK_STREAM : SOCK_DGRAM, 0) or do { print "socket:$!"; exit 2 };
    setsockopt($s, SOL_SOCKET, SO_REUSEADDR, 1);
    my $sa = $six ? pack_sockaddr_in6($p, inet_pton(AF_INET6, $a)) : pack_sockaddr_in($p, inet_aton($a));
    if (bind($s, $sa)) { print "bound"; exit 0 }
    print $!{EPERM} ? "EPERM" : "error:$!"; exit 1' "$@" 2>&1
}
# shellcheck disable=SC2086 # t is three words
for t in "tcp 127.0.0.1 2283" "tcp ::1 2283" "tcp 127.0.0.2 8410" "tcp 127.0.0.2 8412" "tcp 127.0.0.2 8414" "udp 0.0.0.0 5353" "udp 0.0.0.0 8415"; do
  set -- $t
  r=$(b "$2" "$3" "$1")
  [ "$r" = EPERM ] && ok "cannot bind $1 $2:$3 (refused)" || bad "bind $1 $2:$3: $r"
done
# shellcheck disable=SC2086 # t is three words
for t in "tcp 127.0.0.1 20000" "udp 127.0.0.1 20000"; do
  set -- $t
  r=$(b "$2" "$3" "$1")
  [ "$r" = bound ] && ok "can bind its own port $1 $2:$3" || bad "cannot bind its own port $1 $2:$3: $r"
done
# New connections to this computer's services: refused by the firewall.
# shellcheck disable=SC2086 # the two addresses on lan, when there is one
for u in http://127.0.0.1:8411/ http://127.0.0.1:2283/ http://127.0.0.1:5432/ "http://[::1]:8411/" http://127.0.0.1:8412/ https://127.0.0.1:8414/ ${lan:+http://$lan/ https://$lan/}; do
  curl -sk -m 5 -o /dev/null "$u" && bad "reached $u" || ok "no connection to $u"
done
# UDP: mDNS (5353, where avahi listens, so only the firewall can refuse
# it) and remote access (8415, often nothing there) are refused too.
for p in 5353 8415; do
  # shellcheck disable=SC2016 # perl code
  r=$(timeout 10 perl -MSocket -MErrno -e '
    socket(my $s, AF_INET, SOCK_DGRAM, 0) or exit 2;
    connect($s, pack_sockaddr_in($ARGV[0], inet_aton("127.0.0.1"))) or do { print "connect:$!"; exit 1 };
    send($s, "x", 0); my $v = ""; vec($v, fileno($s), 1) = 1;
    select($v, undef, undef, 2); my $k = recv($s, my $buf, 16, MSG_DONTWAIT);
    print defined($k) ? "answer" : ($!{ECONNREFUSED} ? "refused" : ($!{EAGAIN} ? "no answer, not refused" : "error:$!"))' "$p" 2>&1)
  [ "$r" = refused ] && ok "UDP to 127.0.0.1:$p refused" || bad "UDP to 127.0.0.1:$p: $r"
done
if command -v podman >/dev/null; then
  echo "$M at: podman"
  g=$(timeout 30 podman info --format '{{.Store.GraphRoot}}' 2>/dev/null)
  [ "$g" = "$HOME/.local/share/containers/storage" ] && ok "podman's store is in its home" || bad "podman's store: '$g' ($(timeout 30 podman info 2>&1 | tail -2 | tr '\n' ' '))"
  map=$(timeout 30 podman unshare cat /proc/self/uid_map 2>&1)
  echo "$map" | grep -qE '^ *1 +200000 +65536$' && ok "its containers' ids are 200000-265535" || bad "podman unshare uid_map: $(echo "$map" | tr '\n' ';')"
  # As a container's user (uid 1 inside: 200000 on the system).
  cu() { timeout 30 podman unshare setpriv --reuid=1 --regid=1 --clear-groups "$@"; }
  [ "$(cu id -u 2>/dev/null)" = 1 ] && ok "a container user can be made" || bad "no container user: $(cu id -u 2>&1 | tail -1)"
  cu curl -s -m 5 -o /dev/null http://127.0.0.1:8411/ && bad "a container user reached 127.0.0.1:8411" || ok "a container user cannot reach 127.0.0.1:8411"
  # shellcheck disable=SC2016 # perl code
  r=$(cu perl -MSocket -MErrno -e 'socket(my $s, AF_INET, SOCK_STREAM, 0) or exit 2; setsockopt($s, SOL_SOCKET, SO_REUSEADDR, 1); print bind($s, pack_sockaddr_in(2283, inet_aton("127.0.0.1"))) ? "bound" : ($!{EPERM} ? "EPERM" : "error:$!")' 2>&1)
  [ "$r" = EPERM ] && ok "a container user cannot bind 127.0.0.1:2283" || bad "a container user, bind 127.0.0.1:2283: $r"
else
  note "no podman in this image"
fi
echo "$M END"
UPROBE
uprobe_b64=$(base64 -w0 <<<"$uprobe")

# Test helper for the home-network ports: listens as the user (TCP: says
# hello to each connection; UDP: answers each datagram), or connects as a
# device on the home network would (exit 0 when it gets the hello; with
# "connect", when the connection is accepted at all).
read -r -d '' netpl <<'NETPL' || true
use strict; use IO::Socket::INET;
my ($mode, $at) = @ARGV;
if ($mode eq 'tcp-listen') {
    my $l = IO::Socket::INET->new(LocalAddr => '0.0.0.0', LocalPort => $at, Listen => 5, ReuseAddr => 1) or die "listen $at: $!";
    while (my $c = $l->accept) { print $c "hello\n"; close $c; }
} elsif ($mode eq 'udp-listen') {
    my $s = IO::Socket::INET->new(LocalAddr => '0.0.0.0', LocalPort => $at, Proto => 'udp') or die "udp $at: $!";
    while (1) { my $b; my $p = $s->recv($b, 100); $s->send("hello\n", 0, $p) if defined $p; }
} elsif ($mode eq 'tcp' || $mode eq 'connect') {
    my $c = IO::Socket::INET->new(PeerAddr => $at, Timeout => 5) or exit 1;
    exit 0 if $mode eq 'connect';
    my $r = ''; eval { local $SIG{ALRM} = sub { die }; alarm 5; $r = <$c>; alarm 0; };
    exit((defined $r && $r =~ /hello/) ? 0 : 1);
} elsif ($mode eq 'udp') {
    my $s = IO::Socket::INET->new(PeerAddr => $at, Proto => 'udp') or exit 2;
    $s->send('x'); my $r = '';
    eval { local $SIG{ALRM} = sub { die }; alarm 4; $s->recv($r, 100); alarm 0; };
    exit($r =~ /hello/ ? 0 : 1);
}
exit 2;
NETPL
netpl_b64=$(base64 -w0 <<<"$netpl")

read -r -d '' guest <<GUEST || true
set -u
A=http://127.0.0.1:8411/api/v1/live
J=(--unix-socket /run/alp/api/console.sock -b /run/tt-jar -c /run/tt-jar -H 'Origin: http://127.0.0.1:8411' -H 'Content-Type: application/json')
code() { curl -s -m 60 -o /run/tt-body -w '%{http_code}' "\${J[@]}" "\$@"; }
ok() { echo "ok:   \$1"; }
bad() { echo "FAIL: \$1"; }
note() { echo "note: \$1"; }
# Progress on the serial console: a run that times out shows its last step
# in run-vm.sh's "Last console lines" (CI run 50203019872 showed none).
step() { echo "TT-STEP \$* (uptime \$(cut -d' ' -f1 /proc/uptime))" >/dev/console 2>/dev/null; }
start() { code -X POST \$A/terminal/start -d "{\"password\":\"\$1\"}"; }
active() { systemctl is-active --quiet alp-terminal.service; }
# Wait up to \$1 seconds for the unit to end.
ended() { for _ in \$(seq "\$1"); do active || return 0; sleep 1; done; return 1; }
none_left() { ! pgrep -u 58413 >/dev/null; }
ws() { curl -s -m "\$1" -o /dev/null -H "Origin: \$2" -H 'Sec-WebSocket-Protocol: tty' "\$3"; }
echo TT-BEGIN
echo $ptyd_b64 | base64 -d >/run/tt-ptyd.pl
echo $uprobe_b64 | base64 -d >/run/tt-uprobe.sh
echo $netpl_b64 | base64 -d >/run/tt-net.pl
chmod 0644 /run/tt-ptyd.pl /run/tt-uprobe.sh /run/tt-net.pl
# A pty as the screen makes it (as alp-kiosk, or as \$2 when given); prints its number.
pty_new() {
  local d=/run/tt-pty-\$1 who=\${2:-alp-kiosk}
  # One helper per name: an older one would write into the new folder.
  [ -s "\$d.pid" ] && kill "\$(cat "\$d.pid")" 2>/dev/null
  rm -rf "\$d"; mkdir -m 0700 "\$d"; chown "\$who:" "\$d"
  setpriv --reuid="\$who" --regid="\$who" --clear-groups perl /run/tt-ptyd.pl "\$d" >/dev/null 2>"\$d.err" &
  echo "\$!" >"\$d.pid"
  for _ in \$(seq 40); do [ -s "\$d/n" ] && break; sleep 0.25; done
  cat "\$d/n" 2>/dev/null
}
pty_type() { printf '%s\n' "\$2" >"/run/tt-pty-\$1/in"; }
pty_release() { touch "/run/tt-pty-\$1/release"; }
pty_eof() { for _ in \$(seq "\$2"); do [ -e "/run/tt-pty-\$1/eof" ] && return 0; sleep 1; done; return 1; }
note "ttyd: \$(ttyd --version 2>&1 | head -1)"
for b in cron crond atd at anacron; do command -v "\$b" >/dev/null && bad "\$b is in the image"; done
ok "checked: no cron or at"
# The console API is on two sockets whose file permissions are the access
# control (ADR 0040): the Terminal's user and the photo service's users
# cannot even connect; the web server's user reaches only the phone socket's
# three routes.
[ "\$(stat -c '%a %G' /run/alp/api/console.sock)" = '660 alp-kiosk' ] && ok "console.sock is 660 alp-kiosk" || bad "console.sock: \$(stat -c '%a %G' /run/alp/api/console.sock)"
[ "\$(stat -c '%a %G' /run/alp/api/phone.sock)" = '660 www-data' ] && ok "phone.sock is 660 www-data" || bad "phone.sock: \$(stat -c '%a %G' /run/alp/api/phone.sock)"
for who in 58413 58415 50000 65534; do
  for sock in console phone; do
    setpriv --reuid=\$who --regid=\$who --clear-groups curl -s -m 5 -o /dev/null --unix-socket /run/alp/api/\$sock.sock "http://127.0.0.1:8411/api/v1/live/gallery/gate"
    rc=\$?
    [ "\$rc" != 0 ] && ok "uid \$who cannot connect to \$sock.sock (curl \$rc)" || bad "uid \$who reached \$sock.sock"
  done
done
www() { setpriv --reuid=www-data --regid=www-data --clear-groups curl -s -m 10 -o /dev/null -w '%{http_code}' --unix-socket /run/alp/api/phone.sock "\$@"; }
[ "\$(www http://127.0.0.1:8411/api/v1/live/state)" = 404 ] && ok "phone.sock: state is 404" || bad "phone.sock serves state"
[ "\$(www http://127.0.0.1:8411/api/v1/live/console/signin)" = 404 ] && ok "phone.sock: console/signin is 404" || bad "phone.sock serves console/signin"
[ "\$(www http://127.0.0.1:8411/live/)" = 404 ] && ok "phone.sock: the UI is 404" || bad "phone.sock serves the UI"
[ "\$(www http://127.0.0.1:8411/api/v1/live/gallery/gate)" = 401 ] && ok "phone.sock: gallery/gate answers (401 when signed out)" || bad "phone.sock: gallery/gate: \$(www http://127.0.0.1:8411/api/v1/live/gallery/gate)"
setpriv --reuid=www-data --regid=www-data --clear-groups curl -s -m 5 -o /dev/null --unix-socket /run/alp/api/console.sock http://127.0.0.1:8411/api/v1/live/state && bad "www-data reached console.sock" || ok "www-data cannot connect to console.sock"
[ -e /var/lib/systemd/linger/alp-term ] && bad "alp-term lingers" || ok "no lingering user manager"
[ "\$(id -u alp-term)" = 58413 ] && ok "user alp-term is 58413" || bad "alp-term: \$(id alp-term 2>&1)"

r=\$(code -X POST \$A/admin-shell/start -d '{"password":"$pw","pts":0}')
[ "\$r" = 409 ] && grep -q admin_shell.no_password /run/tt-body && ok "admin shell before any password: 409" || bad "admin shell before any password: \$r \$(cat /run/tt-body)"
systemctl is-active --quiet 'alp-admin-shell@*.service' && bad "an admin shell runs without a password" || ok "no admin shell without a password"
[ "\$(code -X POST \$A/password/setup -d '{"password":"$pw"}')" = 200 ] && ok "password setup" || bad "password setup: \$(cat /run/tt-body)"
st=\$(curl -s -m 30 "\${J[@]}" \$A/state | tr -d '\n ')
echo "\$st" | grep -q '"terminal"' && echo "\$st" | grep -q 'features":\[[^]]*"terminal"' && ok "feature terminal is on" || bad "feature terminal missing"
echo "\$st" | grep -q '"terminal":{"state":"off"}' && ok "state: off" || bad "state: \$(echo "\$st" | grep -o '"terminal":{[^}]*}')"

# The sandbox, with the unit's own settings and a probe in place of ttyd.
step "ttyd sandbox"
lan=\$(ip -4 -o addr show scope global | awk '{print \$4}' | cut -d/ -f1 | head -1)
# The test VM may have no network address: give it one on a dummy
# interface (review). A connection to any own address leaves through lo,
# the same as on real hardware.
if [ -z "\$lan" ]; then
  ip link add alpt0 type dummy && ip addr add 192.0.2.10/24 dev alpt0 && ip link set alpt0 up && lan=192.0.2.10
fi
[ -n "\$lan" ] && ok "own address \$lan" || bad "no own address, not even a dummy one"
tries=9
before=\$(nft list chain inet alp output | grep -o 'packets [0-9]*' | head -1 | cut -d' ' -f2)
mkdir -p /run/systemd/system/alp-terminal.service.d
printf 'ALP_TERM_PATH=probe\n' >/run/alp/terminal.env
alpctl live term-logs || bad "the log page was not written"
[ "\$(stat -c '%U %a' /run/alp-terminal-logs /run/alp-terminal-logs/logs.txt | tr '\n' ' ')" = "root 755 root 644 " ] && ok "log page: root 0755/0644" || bad "log page owner/mode: \$(stat -c '%n %U %a' /run/alp-terminal-logs /run/alp-terminal-logs/logs.txt)"
cat >/run/systemd/system/alp-terminal.service.d/zz-probe.conf <<UNIT
[Service]
Environment=ALP_LAN=\$lan
StandardOutput=journal
StandardError=journal
ExecStart=
ExecStart=/bin/sh -c "echo $probe_b64 | base64 -d | sh"
UNIT
systemctl daemon-reload
systemctl start alp-terminal.service; rc=\$?
[ \$rc = 0 ] && ok "the sandbox starts (the firewall check passed)" || { bad "the sandbox did not start"; journalctl -b -u alp-terminal.service --no-pager -o short -n 40 | sed 's/^/diag: /'; systemctl show alp-terminal.service -p Result -p ExecMainStatus -p ActiveState --no-pager | sed 's/^/diag: /'; }
ended 60 || bad "the probe did not end"
for _ in 1 2 3; do journalctl -u alp-terminal.service -o cat | grep -q 'TP-PROBE END' && break; sleep 2; done
journalctl -u alp-terminal.service -o cat | grep '^TP-PROBE \(ok\|FAIL\|note\):' | sed 's/^TP-PROBE //; s/^/sandbox /' | sed 's/^sandbox ok:   /ok:   sandbox: /; s/^sandbox FAIL: /FAIL: sandbox: /' | sed 's/^sandbox note: /note: sandbox: /'
journalctl -u alp-terminal.service -o cat | grep -q 'TP-PROBE END' || bad "the probe did not finish: \$(journalctl -u alp-terminal.service -o cat | tail -5)"
after=\$(nft list chain inet alp output | grep -o 'packets [0-9]*' | head -1 | cut -d' ' -f2)
[ "\$((after - before))" -ge "\$tries" ] && ok "the firewall rule refused them (\$before -> \$after packets)" || bad "firewall counter \$before -> \$after"
journalctl -b -t alp-terminal -o cat | grep -qx 'program: echo' && ok "the name of a program that ran is in the journal (T4)" || bad "program not logged"
journalctl -b -o cat | grep -q 'cmd-TP-PROBE-typed' && bad "what was typed after a program's name is in the journal" || ok "what was typed after the name is not in the journal"
rm -rf /run/systemd/system/alp-terminal.service.d /run/alp/terminal.env
systemctl daemon-reload
systemctl reset-failed alp-terminal.service 2>/dev/null
none_left && ok "nothing of the probe is left" || bad "alp-term processes left"

# R1: abstract unix sockets are not hidden by the unit's filesystem
# sandbox, and the unit shares the host's network namespace, so every
# abstract listener here is reachable from the session. Allowed: none
# (an X server such as Xwayland on @/tmp/.X11-unix/X0 would let the
# session draw over the kiosk).
abs_allow='^$'
abs=\$(ss -xlH | awk '{print \$5}' | grep '^@' | sort -u)
note "abstract unix listeners: \${abs:-none}"
n=0
for s in \$abs; do echo "\$s" | grep -Eq "\$abs_allow" || { bad "abstract listener reachable from the session: \$s"; n=1; }; done
[ \$n = 0 ] && ok "no abstract unix listener outside the allowlist (R1)"
[ -x /usr/bin/Xwayland ] && bad "Xwayland can start (cage would open an X server)" || ok "no Xwayland binary in the image"
note "DNS: \$(grep -m1 '^nameserver' /etc/resolv.conf 2>/dev/null || echo 'no nameserver line')"

# A real session through the API.
r=\$(start wrong-password-1)
[ "\$r" = 403 ] && grep -q password.wrong /run/tt-body && ok "wrong password: 403" || bad "wrong password: \$r \$(cat /run/tt-body)"
active && bad "a wrong password started a session" || ok "no session after a wrong password"
r=\$(start "$pw")
url=\$(grep -o '"url": *"[^"]*"' /run/tt-body | sed 's/.*"\(http[^"]*\)"/\1/')
[ "\$r" = 200 ] && ok "start: 200" || bad "start: \$r \$(cat /run/tt-body)"
echo "\$url" | grep -Eq '^http://127\.0\.0\.1:8413/[0-9a-f]{32}/\$' && ok "address: loopback, 8413, 128-bit path" || bad "address: \$url"
path=\$(echo "\$url" | cut -d/ -f4)
[ -e /run/alp/terminal.env ] && bad "the session file is left" || ok "the session file is gone"
st=\$(curl -s -m 30 "\${J[@]}" \$A/state | tr -d '\n ')
echo "\$st" | grep -q '"terminal":{"state":"running"}' && ok "state: running" || bad "state: \$(echo "\$st" | grep -o '"terminal":{[^}]*}')"
echo "\$st" | grep -q "\$path" && bad "the state holds the path" || ok "the state never holds the path"
[ "\$(ps -o user= -C ttyd | sort -u)" = alp-term ] && ok "ttyd runs as alp-term" || bad "ttyd runs as: \$(ps -o user= -C ttyd)"
# Every TCP and UDP socket alp-term listens on: exactly one, on loopback
# (libwebsockets binds to 0.0.0.0 when it cannot read the interfaces).
l=\$(ss -Hltune | grep -w 'uid:58413' | awk '{print \$1" "\$5}' | sort -u | tr '\n' ' ')
[ "\$l" = "tcp 127.0.0.1:8413 " ] && ok "the session's only listener is 127.0.0.1:8413" || bad "alp-term listens on: \${l:-nothing}"
r=\$(curl -s -m 10 -o /run/tt-page -w '%{http_code}' "\$url")
[ "\$r" = 200 ] && ok "the address answers 200" || bad "the address: \$r"
for u in http://127.0.0.1:8413/ "http://127.0.0.1:8413/0123456789abcdef0123456789abcdef/"; do
  r=\$(curl -s -m 10 -o /dev/null -w '%{http_code}' "\$u")
  [ "\$r" = 404 ] && ok "another path: 404 (\${u#http://127.0.0.1:8413})" || bad "\$u answered \$r"
done
r=\$(start "$pw")
[ "\$r" = 409 ] && grep -q terminal.running /run/tt-body && ok "second start: 409" || bad "second start: \$r \$(cat /run/tt-body)"
wsurl="ws://127.0.0.1:8413/\$path/ws"
if curl -V | grep -qw ws; then
  ws 4 http://127.0.0.1:8411 "\$wsurl"; rc=\$?
  [ "\$rc" != 28 ] && ok "WebSocket from another origin refused (curl \$rc)" || bad "WebSocket from another origin was held"
  (ws 6 http://127.0.0.1:8413 "\$wsurl"; echo \$? >/run/tt-ws1) &
  sleep 2
  ws 3 http://127.0.0.1:8413 "\$wsurl"; rc=\$?
  [ "\$rc" != 28 ] && ok "a second WebSocket client is refused (curl \$rc)" || bad "a second client was held"
  wait
  [ "\$(cat /run/tt-ws1)" = 28 ] && ok "the first WebSocket client was held" || bad "the first client: curl \$(cat /run/tt-ws1)"
  ended 10 && ok "the session ended when its client left (--once)" || bad "the session went on after its client left"
  sleep 3
  curl -s -m 30 "\${J[@]}" \$A/state | tr -d '\n ' | grep -q '"terminal":{"state":"off"}' && ok "state: off again" || bad "state not off after --once"
else
  note "this curl has no WebSocket support: WebSocket checks skipped"
  code -X POST \$A/terminal/stop -d '{}' >/dev/null
fi
[ -n "\$path" ] && journalctl -b -o cat | grep -qF "\$path" && bad "the path is in the journal" || ok "the path is not in the journal"
grep -rqs "\$path" /var/log && bad "the path is in /var/log" || ok "the path is not in /var/log"

# The console lock ends a session.
r=\$(start "$pw")
[ "\$r" = 200 ] && ok "start again: 200" || bad "start again: \$r \$(cat /run/tt-body)"
old=\$(grep -o '"url": *"[^"]*"' /run/tt-body | sed 's/.*"\(http[^"]*\)"/\1/')
[ "\$(code -X POST \$A/console/lock -d '{}')" = 200 ] && ok "console lock" || bad "console lock: \$(cat /run/tt-body)"
ended 15 && ok "the lock ended the session" || bad "the session went on after the lock"
sleep 1
none_left && ok "no alp-term process left" || bad "left: \$(pgrep -u 58413 -a)"
[ -e /run/alp-terminal-logs ] && bad "the log page is left after the session" || ok "the log page is removed after the session"
r=\$(curl -s -m 5 -o /dev/null -w '%{http_code}' "\$old"); rc=\$?
[ "\$rc" != 0 ] && ok "the old address answers nothing (curl \$rc)" || bad "the old address answered \$r"
r=\$(start "$pw")
[ "\$r" = 401 ] && ok "locked console: start refused (401)" || bad "locked console: start \$r"

# terminal/stop.
[ "\$(code -X POST \$A/console/signin -d '{"password":"$pw"}')" = 200 ] && ok "sign in again" || bad "sign in: \$(cat /run/tt-body)"
[ "\$(start "$pw")" = 200 ] && ok "start: 200" || bad "start: \$(cat /run/tt-body)"
[ "\$(code -X POST \$A/terminal/stop -d '{}')" = 200 ] && ok "stop: 200" || bad "stop: \$(cat /run/tt-body)"
ended 15 && ok "stop ended the session" || bad "the session went on after stop"
none_left && ok "no alp-term process left" || bad "left: \$(pgrep -u 58413 -a)"
[ "\$(code -X POST \$A/terminal/stop -d '{}')" = 200 ] && ok "stop with no session: 200" || bad "stop again: \$(cat /run/tt-body)"

# Review question: ttyd compares the WebSocket path only up to the
# request's own length, so a client asking for / may pass its path check.
if curl -V | grep -qw ws && [ "\$(start "$pw")" = 200 ]; then
  ws 3 http://127.0.0.1:8413 ws://127.0.0.1:8413/; rc=\$?
  [ "\$rc" = 28 ] && note "ttyd held a WebSocket on / (path check is a prefix match)" || note "ttyd refused a WebSocket on / (curl \$rc)"
  code -X POST \$A/terminal/stop -d '{}' >/dev/null
  ended 15 || bad "the session went on after stop"
fi

# The maintenance terminal (ADR 0043).
step "maintenance terminal"
# A start on a new pty of the screen's user (named \$2); its number is in \$P.
# Not in \$(...): P must reach the caller (the code is in \$R).
ash() { P=\$(pty_new "\$2" "\${3:-}"); R=\$(code -X POST \$A/admin-shell/start -d "{\"password\":\"\$1\",\"pts\":\${P:-0}}"); }
ash_active() { systemctl is-active --quiet 'alp-admin-shell@*.service'; }
ash_gone() { for _ in \$(seq "\$1"); do ash_active || return 0; sleep 1; done; return 1; }
# Keys typed in the window (pty \$P, helper a), then Enter.
inj() { pty_type a "\$1"; }
alpd_ev() { journalctl -b -u alpd.service -o cat | grep -c "ALP-EVENT admin_shell \$1"; }
signin() { [ "\$(code -X POST \$A/console/signin -d '{"password":"$pw"}')" = 200 ] && ok "sign in again (\$1)" || bad "sign in (\$1): \$(cat /run/tt-body)"; }
echo "\$st" | grep -q 'features":\[[^]]*"admin_shell"' && ok "feature admin_shell is on" || bad "feature admin_shell missing"
[ "\$(code -X POST \$A/admin-shell/start -d '{"password":"$pw"}')" = 400 ] && ok "admin shell without the window's pty: 400" || bad "admin shell without a pty: \$(cat /run/tt-body)"
ash "$pw" root root; r=\$R
[ "\$r" = 400 ] && grep -q admin_shell.pty /run/tt-body && ok "admin shell on a pty that is not the screen's: 400" || bad "admin shell on root's pty: \$r \$(cat /run/tt-body)"
[ "\$(code -X POST \$A/admin-shell/start -d '{"password":"$pw","pts":999999}')" = 400 ] && ok "admin shell on a pty that does not exist: 400" || bad "admin shell on pts 999999: \$(cat /run/tt-body)"
ash_active && bad "a bad pty started the admin shell" || ok "no admin shell on a bad pty"
# Review S1: a pty the limited user made (uid 58415) is refused by alpd,
# and by the units' own check even when it was handed to the screen's user
# afterwards and a ticket is there (a start racing a closed window).
ash "$pw" x alp-user; r=\$R
[ "\$r" = 400 ] && grep -q admin_shell.pty /run/tt-body && ok "admin shell on the limited user's pty: 400" || bad "admin shell on uid 58415's pty: \$r \$(cat /run/tt-body)"
# Started by hand with a ticket, on that pty handed to the screen's user.
refusals() { journalctl -b -t alp-pty-check -o cat | grep -c "refused pts/\$P: the other end is held by uid 58415"; }
foreign() {
  local before; before=\$(refusals)
  chown alp-kiosk "/dev/pts/\$P"
  echo 1 >"/run/alp/\$1.ok"; chmod 0600 "/run/alp/\$1.ok"
  # --no-block and a bounded wait: the test never hangs on the unit.
  systemctl start --no-block "alp-\$1@\$P.service" 2>/dev/null
  for _ in \$(seq 10); do systemctl is-active --quiet "alp-\$1@\$P.service" && break; systemctl is-failed --quiet "alp-\$1@\$P.service" && break; sleep 1; done
  systemctl is-active --quiet "alp-\$1@\$P.service" && bad "alp-\$1@\$P runs on a pty whose other end is not the screen's" || ok "alp-\$1: the unit refuses a pty whose other end is not the screen's"
  rm -f "/run/alp/\$1.ok"
  systemctl stop "alp-\$1@\$P.service" 2>/dev/null
  systemctl reset-failed "alp-\$1@\$P.service" 2>/dev/null
  pgrep -t "pts/\$P" bash >/dev/null && bad "a shell runs on the limited user's pty" || ok "alp-\$1: no shell on the limited user's pty"
  [ "\$(refusals)" -gt "\$before" ] && ok "alp-\$1: the refusal is in the journal" || bad "alp-\$1: no alp-pty-check line: \$(journalctl -b -t alp-pty-check -o cat | tail -2)"
  kill "\$(cat /run/tt-pty-x.pid)" 2>/dev/null
}
foreign admin-shell
ash wrong-password-a a; r=\$R
[ "\$r" = 403 ] && ok "admin shell, wrong password: 403" || bad "admin shell, wrong password: \$r \$(cat /run/tt-body)"
ash_active && bad "a wrong password started the admin shell" || ok "no admin shell after a wrong password"
P=\$(pty_new a)
systemctl start "alp-admin-shell@\$P.service" 2>/dev/null
sleep 1
ash_active && bad "the unit starts without alpd's ticket" || ok "the unit does not start without alpd's ticket"
systemctl reset-failed 'alp-admin-shell@*.service' 2>/dev/null
ash "$pw" a; r=\$R
[ "\$r" = 200 ] && ok "admin shell start: 200" || { bad "admin shell start: \$r \$(cat /run/tt-body)"; journalctl -b -u "alp-admin-shell@\$P.service" --no-pager -o short -n 20 | sed 's/^/diag: /'; }
pty_release a
sleep 2
ash_active && ok "the admin shell runs" || bad "the admin shell does not run"
[ -e /run/alp/admin-shell.ok ] && bad "the start ticket is left" || ok "the start ticket is used up"
[ "\$(cat /sys/class/tty/tty0/active)" = tty1 ] && ok "the screen stays in front (no switch to another console)" || bad "in front: \$(cat /sys/class/tty/tty0/active)"
p=\$(pgrep -o -t "pts/\$P" bash)
[ -n "\$p" ] && [ "\$(ps -o user= -p "\$p")" = admin ] && ok "bash runs as admin on the window's pty" || bad "pts/\$P: \$(ps -o user=,tty=,args= -t "pts/\$P")"
grep -q 'ALP-OS maintenance terminal' /run/tt-pty-a/out && ok "the window shows the shell's greeting" || bad "nothing in the window: \$(tail -c 300 /run/tt-pty-a/out)"
[ "\$(code -X POST \$A/admin-shell/start -d '{"password":"$pw","pts":0}')" = 409 ] && grep -q admin_shell.running /run/tt-body && ok "second admin shell start: 409" || bad "second admin shell start: \$(cat /run/tt-body)"
curl -s -m 30 "\${J[@]}" \$A/state | tr -d '\n ' | grep -q '"admin_shell":{"state":"running"}' && ok "state: admin shell running" || bad "admin shell state not running"
[ "\$(alpd_ev started)" -ge 1 ] && ok "alpd recorded the start" || bad "no admin_shell started event from alpd"
# sudo in the window with the ALP-OS Password (pam_access, PAM_TTY pts/N).
inj "sudo id"
sleep 3
inj "$pw"
sleep 4
grep -q 'uid=0(root)' /run/tt-pty-a/out && ok "sudo works in the window" || bad "sudo in the window: \$(tail -c 300 /run/tt-pty-a/out)"
# sudo's own log line holds the whole command line, so it writes none (ADR 0062).
journalctl -b -o cat | grep -q 'COMMAND=' && bad "a command line of sudo is in the journal" || ok "no command line of sudo is in the journal"
# A refusal only: the audit's own sudo line names pam_access as a grantor
# with res=success (CI run 49512123164).
journalctl -b -o cat | grep -qE 'pam_access.*(denied|res=failed).*admin|pam_access.*admin.*(denied|res=failed)' && bad "pam_access refused admin: \$(journalctl -b -o cat | grep 'pam_access' | tail -2)"
journalctl -b -t alp-admin-shell -o cat | grep -qx 'program: sudo id' && ok "the program's name is in the journal" || bad "sudo id not logged"
journalctl -b -o cat | grep -qF "$pw" && bad "the password is in the journal" || ok "the password is not in the journal"
[ "\$(code -X POST \$A/console/lock -d '{}')" = 200 ] && ok "console lock" || bad "console lock: \$(cat /run/tt-body)"
ash_gone 15 && ok "the lock ended the admin shell" || bad "the admin shell went on after the lock"
sleep 2
pgrep -u admin >/dev/null && bad "admin processes left: \$(pgrep -u admin -a)" || ok "no admin process left"
pty_eof a 10 && ok "the window's side saw the end (the window closes)" || bad "the window's side did not see the end"
[ "\$(alpd_ev stopped)" -ge 1 ] && ok "alpd recorded the end" || bad "no admin_shell stopped event from alpd"
L=/var/lib/alp/live/admin-shell.log
[ "\$(stat -c '%U %a' \$L 2>/dev/null)" = "root 600" ] && ok "lasting record: root 0600 on the stick" || bad "lasting record: \$(stat -c '%n %U %a' \$L 2>&1)"
grep -Eq '^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:]{8}Z opened ALP-OS Password checked\$' \$L && ok "lasting record: the opening" || bad "no opening in the record: \$(tail -3 \$L)"
tail -1 \$L | grep -q ' closed screen locked\$' && ok "lasting record: closed, screen locked" || bad "record's last line: \$(tail -1 \$L)"
systemctl is-failed --quiet 'alp-admin-shell@*.service' && bad "the unit is failed after a normal end" || ok "the unit ended cleanly"
signin lock

# "Lock after" one minute: typing keeps the session (and the console) open.
[ "\$(code -X POST \$A/prefs -d '{"idle_lock_seconds":60}')" = 200 ] && ok "lock after 60 s" || bad "prefs: \$(cat /run/tt-body)"
ash "$pw" a; [ "\$R" = 200 ] && ok "admin shell start again" || bad "start again: \$(cat /run/tt-body)"
pty_release a
for _ in 1 2 3 4 5 6; do sleep 15; inj "true"; done
ash_active && ok "typing kept it open past the lock time (90 s)" || bad "it ended although someone typed"
inj "exit"
ash_gone 10 && ok "exit ended it" || bad "exit did not end it"
pty_eof a 10 && ok "exit: the window's side saw the end" || bad "exit: the window's side did not see the end"
ash "$pw" a; [ "\$R" = 200 ] && ok "admin shell start, nobody types" || bad "start: \$(cat /run/tt-body)"
pty_release a
ash_gone 100 && ok "no typing ended it" || bad "it went on without typing"
signin idle
[ "\$(code -X POST \$A/prefs -d '{"idle_lock_seconds":300}')" = 200 ] || bad "prefs back: \$(cat /run/tt-body)"

# A restart of alpd ends the session and does not start it again (review B1).
ash "$pw" a; [ "\$R" = 200 ] && ok "admin shell start before an alpd restart" || bad "start: \$(cat /run/tt-body)"
pty_release a
systemctl restart alpd.service
for _ in \$(seq 30); do curl -s -m 5 -o /dev/null "\${J[@]}" \$A/state && break; sleep 1; done
sleep 3
ash_active && bad "the admin shell runs after the alpd restart" || ok "the alpd restart ended the admin shell"
pgrep -u admin >/dev/null && bad "admin processes after the alpd restart" || ok "no admin process after the alpd restart"
tail -1 \$L | grep -Eq ' closed (ended with alpd|left by an earlier alpd)\$' && ok "lasting record: the end with alpd" || bad "record's last line after the alpd restart: \$(tail -1 \$L)"
grep -c ' opened ' \$L | grep -qx "\$(grep -c ' closed ' \$L)" && ok "lasting record: every opening has its closing" || bad "openings and closings differ: \$(cat \$L)"
grep -qF "$pw" \$L && bad "the password is in the lasting record" || ok "the password is not in the lasting record"
systemctl reset-failed 'alp-admin-shell@*.service' 2>/dev/null
signin restart

# The Settings terminal's limited user (ADR 0047).
step "limited user"
# Not in \$(...): P must reach the caller (the code is in \$R).
ush() { P=\$(pty_new "\$2" "\${3:-}"); R=\$(code -X POST \$A/user-shell/start -d "{\"password\":\"\$1\",\"pts\":\${P:-0}}"); }
ush_active() { systemctl is-active --quiet 'alp-user-shell@*.service'; }
st=\$(curl -s -m 30 "\${J[@]}" \$A/state | tr -d '\n ')
echo "\$st" | grep -q 'features":\[[^]]*"user_shell"' && ok "feature user_shell is on" || bad "feature user_shell missing"
echo "\$st" | grep -q '"user_shell":{"archive":false,"space":null,"state":"off"}' && ok "state: off, no archive home" || bad "user_shell state: \$(echo "\$st" | grep -o '"user_shell":{[^}]*}')"
[ "\$(id -u alp-user)" = 58415 ] && [ "\$(id -G alp-user)" = 58415 ] && ok "user alp-user is 58415, in no other group" || bad "alp-user: \$(id alp-user 2>&1)"
[ -e /var/lib/systemd/linger/alp-user ] && bad "alp-user lingers" || ok "no linger file for alp-user"
ush "$pw" u; r=\$R
[ "\$r" = 409 ] && grep -q user_shell.no_archive /run/tt-body && ok "no archive home: 409 user_shell.no_archive" || bad "without the home: \$r \$(cat /run/tt-body)"
ush_active && bad "a Terminal runs without the home" || ok "no Terminal without the home"
# Test only: a stand-in for the archive home. This VM has no pool (the
# Live image), so alpd's own binding and unbinding of the pool's folder
# (userhome::show/hide) runs in T-SCREEN-02 on an installed system.
mkdir -p /var/home/alp-user
mount -t tmpfs -o mode=0700,uid=58415,gid=58415,size=256m tt-home /var/home/alp-user
# Only the user's own services may listen on the ports its firewall rule
# lets it reach (20000-29999).
l=\$(ss -Hltune 'sport >= :20000 and sport <= :29999' 2>/dev/null | grep -vE 'uid:(58415|2[0-6][0-9]{4})([^0-9]|\$)' || true)
[ -z "\$l" ] && ok "no other program listens on 20000-29999" || bad "other listeners on 20000-29999: \$l"
if systemctl start user@58415.service; then ok "the user's manager started"; else bad "user@58415 did not start"; systemctl status user@58415.service --no-pager -l | tail -n 15 | sed 's/^/diag: /'; fi
# Its first step (alp-user-prepare, as the user, review S3) wrote the file.
[ "\$(stat -c %u /var/home/alp-user/.config/containers/storage.conf 2>/dev/null)" = 58415 ] && ok "the manager's first step wrote storage.conf as the user" || bad "no storage.conf from the manager: \$(stat -c '%n %U' /var/home/alp-user/.config/containers/* 2>&1 | tr '\n' ';')"
# Its use and size limit (the stand-in's 256 MiB).
st=\$(curl -s -m 30 "\${J[@]}" \$A/state | tr -d '\n ')
echo "\$st" | grep -qE '"user_shell":\{"archive":true,"space":\{"limit":268435456,"used":[0-9]+\},"state":"off"\}' && ok "state: the archive home is there, with its use and limit" || bad "state does not see the home: \$(echo "\$st" | grep -o '"user_shell":{[^}]*}[^}]*}')"
# Results of a probe run (marker UP), named; the private /tmp and IPC checks.
probe_results() {
  grep -E '^UP (ok|FAIL|note):' "\$2" | sed -E "s/^UP (ok|FAIL|note): +/\\1: \$1: /"
  [ -e "/tmp/tt-tmp-\$3" ] && bad "\$1: its /tmp is the system's" || ok "\$1: its /tmp is its own"
  ipc=\$(sed -n 's/^UP ipc //p' "\$2")
  [ -n "\$ipc" ] && [ "\$ipc" != "\$(readlink /proc/1/ns/ipc)" ] && ok "\$1: its own IPC namespace" || bad "\$1: IPC namespace \$ipc is the system's"
}
# A command in the user's manager, as the user would run it.
urun() { (cd / && setpriv --reuid=58415 --regid=58415 --clear-groups env -i HOME=/var/home/alp-user USER=alp-user PATH=/usr/bin:/bin:/usr/sbin:/sbin XDG_RUNTIME_DIR=/run/user/58415 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/58415/bus timeout 200 systemd-run --user --quiet --collect "\$@"); }
# The probe inside the manager's own sandbox (its services and containers).
step "limited user: probe in the user's manager"
# shellcheck disable=SC2016 # expands in the user's shell
urun --wait bash -c 'bash /run/tt-uprobe.sh mgr "\$1" >"\$HOME/probe-mgr.out" 2>&1' _ "\$lan" || bad "the probe did not run in the user's manager"
grep -q '^UP END' /var/home/alp-user/probe-mgr.out 2>/dev/null || bad "the manager probe did not finish: \$(tail -c 400 /var/home/alp-user/probe-mgr.out 2>&1)"
probe_results "user manager" /var/home/alp-user/probe-mgr.out mgr
n=\$(journalctl -b _UID=58415 -o cat --no-pager | grep -cE 'podman-(restart|auto-update|clean-transient)\\.service: Failed' || true)
[ "\$n" = 0 ] && ok "podman's user units did not fail in the user's manager" || bad "podman's user units failed \$n times: \$(journalctl -b _UID=58415 -o cat --no-pager | grep -E 'podman' | tail -n 3 | tr '\n' ';')"
step "limited user: pasta"
# pasta, which publishes containers' ports, runs under the manager: it
# cannot take 127.0.0.1:2283, and can take 20001 (the control).
if command -v pasta >/dev/null; then
  urun --unit=tt-pasta-deny pasta -f -q -t 127.0.0.1/2283 -u none -T none -U none -- sleep 15
  urun --unit=tt-pasta-allow pasta -f -q -t 127.0.0.1/20001 -u none -T none -U none -- sleep 15
  sleep 5
  ss -Hltne 'sport = :2283' | grep -q 'uid:58415' && bad "pasta published 127.0.0.1:2283 for the user" || ok "pasta cannot publish 127.0.0.1:2283 for the user"
  ss -Hltne 'sport = :20001' | grep -q 'uid:58415' && ok "pasta can publish its own port 20001 (control)" || { bad "pasta did not publish 20001 (control)"; journalctl -b _UID=58415 -o cat --no-pager | grep -i pasta | tail -n 5 | sed 's/^/diag: /'; }
else
  bad "no pasta in the image"
fi
P=\$(pty_new x alp-user)
foreign user-shell
P=\$(pty_new u)
systemctl start "alp-user-shell@\$P.service" 2>/dev/null
sleep 1
ush_active && bad "the Terminal unit starts without alpd's ticket" || ok "the Terminal unit does not start without alpd's ticket"
systemctl reset-failed 'alp-user-shell@*.service' 2>/dev/null
ush wrong-password-u u; r=\$R
[ "\$r" = 403 ] && ok "Terminal, wrong password: 403" || bad "Terminal, wrong password: \$r \$(cat /run/tt-body)"
ush "$pw" u; r=\$R
[ "\$r" = 200 ] && ok "Terminal start: 200" || { bad "Terminal start: \$r \$(cat /run/tt-body)"; journalctl -b -u "alp-user-shell@\$P.service" --no-pager -o short -n 20 | sed 's/^/diag: /'; }
pty_release u
sleep 2
p=\$(pgrep -o -t "pts/\$P" bash)
[ -n "\$p" ] && [ "\$(ps -o user= -p "\$p")" = alp-user ] && ok "bash runs as alp-user on the window's pty" || bad "pts/\$P: \$(ps -o user=,tty=,args= -t "pts/\$P")"
step "limited user: probe in the Terminal session"
pty_type u "bash /run/tt-uprobe.sh shell \$lan >\"\\\$HOME/probe.out\" 2>&1"
for _ in \$(seq 200); do grep -q '^UP END' /var/home/alp-user/probe.out 2>/dev/null && break; sleep 1; done
grep -q '^UP END' /var/home/alp-user/probe.out 2>/dev/null || bad "the probe did not finish: \$(tail -c 400 /run/tt-pty-u/out)"
probe_results "limited user" /var/home/alp-user/probe.out shell
[ "\$(code -X POST \$A/console/lock -d '{}')" = 200 ] && ok "console lock" || bad "console lock: \$(cat /run/tt-body)"
for _ in \$(seq 15); do ush_active || break; sleep 1; done
ush_active && bad "the Terminal went on after the lock" || ok "the lock ended the Terminal"
pty_eof u 10 && ok "the Terminal window's side saw the end" || bad "the Terminal window's side did not see the end"
step "limited user: home network ports"
# Owner decision 2026-12-18: the user's services are reachable on
# 20000-20099 from the home network only. A stand-in for a phone at home:
# a network namespace behind a veth pair, so its packets come in on
# alpt1, not on lo, and the input chain decides as for a real device.
if ip netns add ttlan && ip link add alpt1 type veth peer name alpt1p netns ttlan; then
  ip addr add 192.168.77.1/24 dev alpt1; ip addr add 100.64.77.1/24 dev alpt1; ip link set alpt1 up
  ip -n ttlan addr add 192.168.77.2/24 dev alpt1p; ip -n ttlan addr add 100.64.77.2/24 dev alpt1p; ip -n ttlan link set alpt1p up
  # The user's own services, in its manager (its bind rules apply).
  urun --unit=tt-lan-t20000 perl /run/tt-net.pl tcp-listen 20000
  urun --unit=tt-lan-u20000 perl /run/tt-net.pl udp-listen 20000
  urun --unit=tt-lan-t20100 perl /run/tt-net.pl tcp-listen 20100
  # A container's port as podman publishes it (pasta, on all addresses).
  urun --unit=tt-lan-pasta pasta -f -q -t 20002 -u none -T none -U none -- sleep 120
  sleep 5
  lan() { ip netns exec ttlan perl /run/tt-net.pl "\$@"; }
  lan tcp 192.168.77.1:20000 && ok "home network: the user's TCP service on 20000 answers" || bad "home network: no answer from the user's TCP 20000"
  lan udp 192.168.77.1:20000 && ok "home network: the user's UDP service on 20000 answers" || bad "home network: no answer from the user's UDP 20000"
  lan connect 192.168.77.1:20002 && ok "home network: a container port pasta publishes on 20002 is reachable" || bad "home network: pasta's 20002 is not reachable"
  perl /run/tt-net.pl tcp 127.0.0.1:20100 && ok "control: the user's 20100 answers on this computer" || bad "control: the user's 20100 does not answer locally"
  lan connect 192.168.77.1:20100 && bad "home network reaches the user's 20100 (loopback only)" || ok "home network cannot reach 20100"
  lan connect 100.64.77.1:20000 && bad "a non-private address (100.64.77.2) reaches the user's 20000" || ok "a non-private address cannot reach 20000"
  ip netns del ttlan
else
  bad "no stand-in home network (veth) for the 20000-20099 check"
fi
systemctl stop user@58415.service
sleep 2
pgrep -u 58415 >/dev/null && bad "processes of alp-user left: \$(pgrep -u 58415 -a | head -5 | tr '\n' ';')" || ok "no process of alp-user left after its manager stopped"
umount /var/home/alp-user
signin user-shell

# The lockout is shared with sign-in.
step "lockout"
for i in 1 2 3 4 5; do r=\$(start "wrong-password-\$i"); done
r=\$(start "wrong-password-6")
[ "\$r" = 429 ] && grep -q retry_after_seconds /run/tt-body && ok "too many wrong passwords: 429" || bad "after 6 wrong: \$r \$(cat /run/tt-body)"
r=\$(code -X POST \$A/console/signin -d '{"password":"$pw"}')
[ "\$r" = 429 ] && ok "sign-in waits too (one counter)" || bad "sign-in after terminal tries: \$r"
active && bad "a session runs" || ok "no session at the end"
echo TT-END
GUEST

# Compressed: run-vm.sh passes the probe in an SMBIOS table (64 KiB in all);
# plain base64 of this script outgrew it and the probe never ran (CI 50215647086).
b64=$(gzip -9c <<<"$guest" | base64 -w0)
status=0
out=$(ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="-/bin/bash -c 'echo $b64 | base64 -d | gzip -dc | bash'" ALP_PROBE_DELAY=15 \
    "$here/run-vm.sh" "$image" 1500 2>&1) || status=$?
res=$(sed -n '/TT-BEGIN/,/TT-END/p' <<<"$out" | tr -d '\r' | grep -E '^(ok|FAIL|note|diag):' || true)
echo "$res"
if (( status != 0 )) || ! grep -q 'TT-END' <<<"$out" || ! grep -q '^ok:' <<<"$res"; then
    tail -n 60 <<<"$out" | tr -d '\r'; echo "FAIL: T-TERM-01 (did not finish)" >&2; exit 1
fi
grep -q '^FAIL:' <<<"$res" && { echo "FAIL: T-TERM-01" >&2; exit 1; }
echo "PASS: T-TERM-01"
