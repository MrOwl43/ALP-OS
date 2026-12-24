#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-SCREEN-04: the first setup's "Keep a second copy on another disk" (owner,
# 0.2.93; where_page.rs, install.rs erase_picked): ALPArchive kept on the USB
# stick, two whole disks erased and made a Btrfs mirror, driven through alpd's
# API in the order the screen sends them (password/setup, install/plan and
# install/start with two data disks, archive/create-pool). CI only (installed
# version). Two independent halves, each on its own CI runner so neither
# nears the hour: "enc" (A, A2, A3, C: four boots, group installed-d) and
# "plain" (B, B2, D, E: four boots, group installed-e; E is the encrypted
# keep, here because this runner had one boot less); "all" runs both. Two
# sparse 24 GiB files per part in this script's own work directory (never a
# disk of this machine).
# A. Encrypted: the plan erases both disks and plans raid1; the start is
#    accepted; the pool is mounted; Data, Metadata and System are RAID1 and
#    no single or DUP chunk is left; the alp-data partition of EACH chosen
#    disk is LUKS; the pool has two devices, both /dev/mapper mappings. A
#    marker file is written. The recovery words' three-word check cannot
#    be skipped (owner, 0.2.93): recovery/commit with "skip_check" is
#    refused (recovery.check_required).
# A2. The same stick restarted: the lock screen's sign-in opens the index
#    and BOTH members (two alp-pool mappings), the pool mounts with two
#    devices and none missing, still RAID1, the marker is intact.
# B. Not encrypted ("protection":"console", files kept unlocked): the same
#    calls; RAID1 as in A, neither member is LUKS, the pool's two devices are
#    the two chosen disks' alp-data partitions. A marker file is written.
# B2. The same stick restarted: the plain pool opens and mounts again with
#    two devices, still RAID1, the marker is intact.
# B2 also: with a kept time a year ahead, a working clock is not moved.
# A2 also: from the sign-in until the archive is open the state never says
#    `missing` (owner report 0.2.93: a warning showed while it opened), and
#    the open state names both disks (`archive.disks`, `place.label`).
#    The typed password made the index's restart slot (30, ADR 0053). A2
#    ends with a planned restart (`power/off` restart): the one-time ticket
#    is written and alpd armed the unlock, so the restart page says the
#    archive opens by itself. The page shows that only for the last moment
#    before the restart, so the fact is read where it cannot be missed:
#    alpd's shutdown line ("opens-by-itself yes", in its log and on the
#    stick's ALP-REPORT drive, read again in A3); a page seen saying the
#    password is needed fails.
# A, A2, A3, C run with the hardware clock in 2020 (ADR 0024): A3 also needs
#    the clock to start no earlier than the last known time.
# A3. After that planned restart, with no password typed: the index opens
#    by itself, both members and the pool follow, the marker is intact, the
#    one-time slot 31 and the ticket are gone, slot 30 stays. The run is
#    then cut off (an unplanned stop, like a power cut).
# C also: after that unplanned stop the index stays locked until the
#    password is typed (ADR 0038 unchanged for power cuts).
# C. The same stick, Start over that erases the archive (owner report
#    0.2.93; decision 2026-12-21: keep is the default). Keeping is refused
#    first (reset.keep_unopenable, nothing deleted): this encrypted pool has
#    no committed recovery words, and the stick's key goes with the index.
#    With "erase_archive" the reset runs, both disks become one empty exFAT
#    partition each, pool.toml is gone, the job names both disks, and the
#    computer restarts by itself.
#    The last warning's token names both disks (review S4). Each disk's key
#    slots were destroyed (review S2): alpd logged `cryptsetup erase` for
#    both, and a header backup taken before the reset no longer opens the
#    key material left on the disk (the same backup opened it before). A
#    third disk with an ext4 file system and a marker file, not part of the
#    pool, keeps its partition table, PARTUUID and marker (review S3).
# D. The plain mirror of B (same stick and disks), Start over that keeps the
#    archive (no "erase_archive", as an older client sends it): the token
#    names no disk to erase, the reset runs and restarts by itself, setup
#    comes back (lock state "setup"), pool.toml is gone, each disk keeps its
#    partition table, PARTUUID, file system UUID and label, the pool still
#    mounts (read-only) and the marker file is intact; the job says both
#    disks were kept. (Opening a kept pool in the next setup on the stick
#    is not built yet; one extra boot.)
# E. A new stick and two new disks, an encrypted mirror kept by Start over
#    (one boot; review B1 and S4). With both members' by-partuuid links
#    hidden (alpd sees no member connected) keeping is refused
#    (reset.keep_unknown); with them back and no recovery words it is
#    refused (reset.keep_unopenable). A known passphrase is then put into
#    recovery slot 1 of both members (a stand-in for committed words). Now
#    the keep runs: setup comes back, pool.toml is gone, each member's LUKS
#    header backup (header and key slots) is byte for byte the same as
#    before, and each still opens with that passphrase from slot 1.
# The password never shows in the output.
#
# Usage: tests/vm/t-screen-04.sh <disk-image> [enc|plain|all]
# shellcheck disable=SC1091
here=$(dirname "$(realpath "$0")")
set -euo pipefail
. "$here/../lib/qa.sh"
image=${1:?usage: t-screen-04.sh <disk-image> [enc|plain|all]}
half=${2:-all}
case $half in enc | plain | all) ;; *) echo "FAIL: unknown half: $half (enc, plain or all)" >&2; exit 2 ;; esac
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }

work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-screen-04.XXXXXX)
trap 'rm -rf "$work"' EXIT
pw=alpha-test-password-s4

fail=0
expect() { # label, ERE, output
    if grep -qE -- "$2" <<<"$3"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}
refuse() { # label, ERE, output: fails when a line matches
    if grep -qE -- "$2" <<<"$3"; then echo "FAIL: $1" >&2; fail=1; else echo "ok:   $1"; fi
}

# Guest side, as root: a cookie jar so the calls after the password are
# signed in, as the screen is. member: the alp-data partition of a disk.
# shellcheck disable=SC2016  # the $... must reach the guest literally
common='set -u
A=http://127.0.0.1:8411/api/v1/live
c() { curl --unix-socket /run/alp/api/console.sock -s -m 600 -b /run/s4-jar -c /run/s4-jar -H "Origin: http://127.0.0.1:8411" -H "Content-Type: application/json" "$@"; }
st() { c -m 30 "$A/state"; }
wait_files() {
    for _ in $(seq 120); do mountpoint -q /var/lib/alp-pool/files && break; sleep 5; done
    mountpoint -q /var/lib/alp-pool/files && echo "S4-FILES yes" || echo "S4-FILES no"
}
d1=$(basename "$(readlink -f /dev/disk/by-id/virtio-ALPDATA07)")
d2=$(basename "$(readlink -f /dev/disk/by-id/virtio-ALPDATA08)")
member() { lsblk -nrpo NAME,PARTLABEL "/dev/$1" | awk '"'"'$2 == "alp-data" { print $1 }'"'"' | head -1; }
pool_facts() {
    btrfs filesystem df /var/lib/alp-pool/files | sed "s/^/S4-DF=/"
    show=$(btrfs filesystem show /var/lib/alp-pool/files)
    sed "s/^/S4-SHOW=/" <<<"$show"
    echo "S4-DEVICES $(grep -o "Total devices [0-9]*" <<<"$show")"
    echo "S4-MAPPER-PATHS $(grep -c "path /dev/mapper/alp-pool-" <<<"$show")"
    m1=$(member "$d1") m2=$(member "$d2")
    for m in "$m1" "$m2"; do
        if [ -z "$m" ]; then echo "S4-MEMBER none"; continue; fi
        cryptsetup isLuks "$m" && echo "S4-MEMBER luks" || echo "S4-MEMBER plain"
        grep -q "path $m\$" <<<"$show" && echo "S4-IN-POOL partition"
    done
    echo "S4-MAPPINGS $(find /dev/mapper -name "alp-pool-*" | wc -l)"
}
make_mirror() {
    choice="\"system\":null,\"keep_running\":true,\"internal\":true,\"data\":[\"$d1\",\"$d2\"]"
    plan=$(c -X POST "$A/install/plan" -d "{$choice}")
    n=$(grep -o "\"name\":\"[a-z0-9]*\"" <<<"$plan" | sort -u | grep -cE "\"($d1|$d2)\"")
    echo "S4-ERASES $n"
    echo "S4-PROFILE $(grep -o "\"data_profile\":\"[a-z0-9]*\"" <<<"$plan" | head -1)"
    tok=$(grep -o "\"confirm_token\":\"[0-9a-f]*\"" <<<"$plan" | cut -d"\"" -f4)
    echo "S4-START $(c -o /dev/null -w "%{http_code}" -X POST "$A/install/start" -d "{$choice,\"confirm_erase\":[\"$d1\",\"$d2\"],\"confirm_token\":\"$tok\"}")"
    j=
    for _ in $(seq 150); do
        j=$(st | grep -o "\"install\":{\"available\":[a-z]*,\"job\":{[^}]*}" | head -1)
        grep -q "\"running\":false" <<<"$j" && break
        sleep 2
    done
    echo "S4-JOB $(grep -o "\"result\":\"[^\"]*\"" <<<"$j")"
    echo "S4-POOL-START $(c -X POST "$A/archive/create-pool" -d "{}" | head -c 200)"
    wait_files
}'

out=
run() { # disks part guest-script timeout: sets $out (the run's output)
    local args status=0
    args="-drive if=none,id=m1,format=raw,file=$work/$1-1.raw -device virtio-blk-pci,drive=m1,serial=ALPDATA07"
    # The encrypted part runs on a computer without a working clock.
    [[ $1 != enc ]] || args+=" -rtc base=2020-01-01"
    args+=" -drive if=none,id=m2,format=raw,file=$work/$1-2.raw -device virtio-blk-pci,drive=m2,serial=ALPDATA08"
    # The stick needs a by-id name: keeping it writes the seed onto its own
    # state (ALP-INST-403 without one). Same overlay for both boots of a
    # part pair (the restart).
    out=$(ALP_OVERLAY="$work/stick-$1.qcow2" ALP_DISK_SERIAL=ALPSTICK04 ALP_RAM=${ALP_RAM:-4G} ALP_QEMU_ARGS="$args" ALP_PROBE_DELAY=10 \
        ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <<<"$3") | base64 -d | bash\"" \
        "$here/run-vm.sh" "$image" "$4") || status=$?
    grep -E '^S4-' <<<"$out" | tr -d '\r' || true
    if grep -qF -- "$pw" <<<"$out"; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
    (( status == 0 )) || { echo "FAIL: T-SCREEN-04 (part $2 VM run failed)" >&2; exit 1; }
}

mirror_checks() { # part output: RAID1 everywhere, nothing single or DUP
    expect "$1: the pool is mounted" '^S4-FILES yes' "$2"
    expect "$1: data is RAID1" '^S4-DF=Data, RAID1' "$2"
    expect "$1: metadata is RAID1" '^S4-DF=Metadata, RAID1' "$2"
    expect "$1: system is RAID1" '^S4-DF=System, RAID1' "$2"
    refuse "$1: no single or DUP chunk" '^S4-DF=(Data|Metadata|System), (single|DUP)' "$2"
    expect "$1: the pool has two devices" '^S4-DEVICES Total devices 2$' "$2"
    refuse "$1: no device missing" '^S4-SHOW=.*missing' "$2"
}

if [[ $half != plain ]]; then
# Part A: encrypted mirror.
truncate -s 24G "$work/enc-1.raw" "$work/enc-2.raw"
read -r -d '' guest <<GUEST || true
$common
echo "S4-PW \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/password/setup" -d '{"password":"$pw"}')"
make_mirror
pool_facts
echo "S4-SKIPCHECK \$(c -X POST "\$A/recovery/commit" -d '{"skip_check":true}' | grep -o '"key":"[a-z_.]*"' | head -1)"
echo s4-encrypted > /var/lib/alp-pool/files/s4-mark.txt && sync && echo "S4-MARK written"
s4=\$(st | grep -o '"encrypted":[a-z]*' | head -1); echo "S4-STATE \$s4"
# No answer: say how long the page really takes.
[ -n "\$s4" ] || c -m 300 -o /dev/null -w 'S4-LOG state again: http %{http_code} after %{time_total} s\n' "\$A/state"
journalctl -b -o cat --no-pager | grep -iE 'pool|ALP-STO|ALP-INST' | tail -8 | sed 's/^/S4-LOG /'
GUEST
run enc A "$guest" 1200
expect "A: an encrypting password is set on the stick" '^S4-PW 200' "$out"
expect "A: the plan erases both disks" '^S4-ERASES 2$' "$out"
expect "A: the plan makes a mirror" '^S4-PROFILE "data_profile":"raid1"' "$out"
expect "A: the start is accepted" '^S4-START 202$' "$out"
expect "A: both disks are prepared for the pool" '^S4-JOB "result":"ok"' "$out"
mirror_checks A "$out"
expect "A: both chosen disks are LUKS" '^S4-MEMBER luks' "$out"
refuse "A: no chosen disk is plain or missing" '^S4-MEMBER (plain|none)' "$out"
expect "A: both pool devices are the LUKS mappings" '^S4-MAPPER-PATHS 2$' "$out"
expect "A: the state says encrypted" '^S4-STATE "encrypted":true' "$out"
expect "A: a file is written" '^S4-MARK written' "$out"
expect "A: the three-word check cannot be skipped" '^S4-SKIPCHECK "key":"recovery.check_required"' "$out"

# Part A2: restart; the sign-in opens both members.
read -r -d '' guest <<GUEST || true
$common
echo "S4-SIGNIN \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/console/signin" -d '{"password":"$pw"}')"
saw=no opening=no
for _ in \$(seq 180); do
    s=\$(st | tr -d '\n')
    grep -q '"archive.missing"' <<<"\$s" && saw=yes
    grep -q '"state":"opening"' <<<"\$s" && opening=yes
    mountpoint -q /var/lib/alp-pool/files && break
    sleep 1
done
echo "S4-SAW-MISSING \$saw"
echo "S4-SAW-OPENING \$opening"
wait_files
echo "S4-SNAP \$(st | tr -d '\n')"
pool_facts
grep -qx s4-encrypted /var/lib/alp-pool/files/s4-mark.txt && echo "S4-MARK intact" || echo "S4-MARK lost"
cat /run/alp/archive-open-error 2>/dev/null | sed 's/^/S4-OPEN-ERROR /'
# ADR 0053: the typed password made the restart slot (in a background
# thread after the sign-in).
idx=\$(cryptsetup status alp-index | awk '\$1 == "device:" { print \$2 }')
slot30=no
for _ in \$(seq 60); do
    cryptsetup luksDump "\$idx" | grep -qE '^ +30: luks2' && { slot30=yes; break; }
    sleep 1
done
echo "S4-SLOT30 \$slot30"
# A planned restart: the ticket appears just before it, and alpd's
# shutdown line says whether it armed the unlock (the restart page's last
# line follows from the same fact).
( journalctl -f -n0 -o cat -u alpd.service | grep -m1 --line-buffered 'opens-by-itself' |
    sed -u 's/.*opens-by-itself \([a-z]*\).*/S4-ARMED-LOG \1/' ) &
sleep 1
# ADR 0024: the hardware clock says 2020, so each start begins at the image's
# date. The time is right by the network or by the person's answer (409 once
# synced); the next start must not fall behind it (A3). The wait makes this
# start longer than the next one's, so that without the kept time the ticket
# would be "from the future".
echo "S4-CLOCK-SET \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/clock/base" -d '{"local":false}')"
up=\$(cut -d. -f1 /proc/uptime)
(( up >= 300 )) || sleep \$((300 - up))
echo "S4-RESTART \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/power/off" -d '{"restart":true}')"
# Each is printed when seen: the restart may cut the probe off any time.
seen=no msg=
for _ in \$(seq 900); do
    if [ "\$seen" = no ] && [ -e /var/lib/alp/live/restart-unlock ]; then
        seen=yes; echo "S4-TICKET-SEEN yes"
    fi
    if [ -z "\$msg" ]; then
        msg=\$(st | grep -o '"message": *"Restarting now[^"]*"' | head -1)
        [ -n "\$msg" ] && echo "S4-POWER-MSG \$msg"
    fi
    [ "\$seen" = yes ] && [ -n "\$msg" ] && break
    sleep 0.2
done
sleep 600
GUEST
status=0
args="-drive if=none,id=m1,format=raw,file=$work/enc-1.raw -device virtio-blk-pci,drive=m1,serial=ALPDATA07"
args+=" -drive if=none,id=m2,format=raw,file=$work/enc-2.raw -device virtio-blk-pci,drive=m2,serial=ALPDATA08"
args+=" -rtc base=2020-01-01"
ALP_OVERLAY="$work/stick-enc.qcow2" ALP_DISK_SERIAL=ALPSTICK04 ALP_RAM=${ALP_RAM:-4G} ALP_QEMU_ARGS="$args" ALP_PROBE_DELAY=10 \
    ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <<<"$guest") | base64 -d | bash\"" ALP_SERIAL_COPY="$work/a2.log" \
    "$here/run-vm.sh" "$image" 900 >"$work/a2.out" 2>&1 || status=$?
out=$(tr -d '\r' <"$work/a2.log" 2>/dev/null | grep -E '^S4-' || true)
echo "$out"
if grep -qF -- "$pw" "$work/a2.log" "$work/a2.out" 2>/dev/null; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
grep -q '^S4-RESTART ' <<<"$out" || { tail -n 40 "$work/a2.out"; echo "FAIL: T-SCREEN-04 (part A2 did not reach the restart)" >&2; exit 1; }
out_a2=$out
expect "A2: the lock screen's sign-in is accepted" '^S4-SIGNIN 200' "$out"
mirror_checks A2 "$out"
expect "A2: both members are unlocked" '^S4-MAPPINGS 2$' "$out"
expect "A2: both pool devices are the LUKS mappings" '^S4-MAPPER-PATHS 2$' "$out"
expect "A2: the file is intact" '^S4-MARK intact' "$out"
expect "A2: no \"missing\" warning while the archive opened" '^S4-SAW-MISSING no' "$out"
grep -m1 '^S4-SAW-OPENING ' <<<"$out" || true
snap=$(tr -d '\r' <<<"$out" | grep -m1 '^S4-SNAP ' | cut -d' ' -f2- || true)
if jq -e '(.archive.disks | length == 2) and (.archive.place.label | test(" and ")) and .archive.state == "open"' \
    >/dev/null 2>&1 <<<"$snap"; then
    echo "ok:   A2: the state names both disks of the copy"
else
    echo "FAIL: A2: the state names both disks of the copy: $(jq -c '.archive | {state, disks, place}' <<<"$snap" 2>&1 | head -c 400)" >&2
    fail=1
fi
expect "A2: the typed password made the restart slot" '^S4-SLOT30 yes' "$out"
expect "A2: the planned restart is accepted" '^S4-RESTART 202$' "$out"
expect "A2: the one-time ticket is written before the restart" '^S4-TICKET-SEEN yes' "$out"
refuse "A2: the restart page never says the password is needed" '^S4-POWER-MSG .*Type your' "$out"
# The restart stops the probe too, so the runner may see the probe end
# (status 0) while the shutdown runs: the shutdown having begun after the
# restart was asked counts as the restart (as in part C).
if { (( status != 0 )) && grep -q 'reboot: Restarting system' "$work/a2.log"; } ||
    sed -n '/^S4-RESTART/,$p' "$work/a2.log" | grep -q 'Stopped target .*Graphical Interface'; then
    echo "ok:   A2: the computer restarted"
else
    tail -n 40 "$work/a2.out"; echo "FAIL: A2: no restart after power/off (runner status $status)" >&2; fail=1
fi

# Part A3: after the planned restart, nobody types the password.
read -r -d '' guest <<GUEST || true
$common
wait_files
pool_facts
grep -qx s4-encrypted /var/lib/alp-pool/files/s4-mark.txt && echo "S4-MARK intact" || echo "S4-MARK lost"
mountpoint -q /var/lib/alp-index && echo "S4-INDEX open" || echo "S4-INDEX locked"
idx=\$(cryptsetup status alp-index | awk '\$1 == "device:" { print \$2 }')
slots=\$(cryptsetup luksDump "\$idx" | grep -oE '^ +[0-9]+: luks2' | tr -d ' ' | cut -d: -f1 | tr '\n' ' ')
echo "S4-SLOTS \$slots"
[ -e /var/lib/alp/live/restart-unlock ] && echo "S4-TICKET kept" || echo "S4-TICKET gone"
last=\$(cat /var/lib/alp/live/last-time 2>/dev/null || echo 0)
(( last > 0 && \$(date -u +%s) >= last )) && echo "S4-CLOCK kept" || echo "S4-CLOCK behind \$last"
journalctl -b -o cat --no-pager | grep -c 'clock: moved from' | sed 's/^/S4-CLOCK-MOVED /'
journalctl -b -o cat --no-pager | grep -c 'opened once by itself' | sed 's/^/S4-OPENED-LOG /'
st | grep -o '"console": *{[^}]*}' | head -1 | sed 's/^/S4-CONSOLE /'
# A2's shutdown line, which alpd wrote on the stick's ALP-REPORT drive before
# the restart (alpd's own lock on that drive, read-only).
mkdir -p /run/s4-rep
flock -w 60 /run/alp/report.lock sh -c 'mount -o ro /dev/disk/by-partlabel/ALP-REPORT /run/s4-rep &&
    { tr -d "\r" </run/s4-rep/shutdown-log.txt | grep " reboot: " | tail -n 1 | sed "s/^/S4-A2-SHUTDOWN /"; umount /run/s4-rep; }'
GUEST
run enc A3 "$guest" 900
expect "A3: the clock starts at the last known time, not before" '^S4-CLOCK kept' "$out"
expect "A3: the empty clock was moved up to it" '^S4-CLOCK-MOVED [1-9]' "$out"
expect "A3: the pool opened with no password typed" '^S4-FILES yes' "$out"
mirror_checks A3 "$out"
expect "A3: both members are unlocked" '^S4-MAPPINGS 2$' "$out"
expect "A3: the file is intact" '^S4-MARK intact' "$out"
expect "A3: the index is open" '^S4-INDEX open' "$out"
expect "A3: alpd says the one-time unlock opened it" '^S4-OPENED-LOG [1-9]' "$out"
expect "A3: the one-time ticket is gone" '^S4-TICKET gone' "$out"
expect "A3: the restart slot (30) stays" '^S4-SLOTS .*\b30\b' "$out"
refuse "A3: the one-time slot (31) is gone" '^S4-SLOTS .*\b31\b' "$out"
expect "A3: the password slot (0) stays" '^S4-SLOTS 0 ' "$out"
expect "A3: the screen still asks for the sign-in" '^S4-CONSOLE .*"state": *"locked"' "$out"
# A2's restart page: armed, as alpd's log or its shutdown line on the stick
# says (or the page itself, when the probe caught it).
if grep -qE '^S4-ARMED-LOG yes$|^S4-POWER-MSG .*open by itself' <<<"$out_a2" ||
    grep -qE '^S4-A2-SHUTDOWN .*opens-by-itself yes' <<<"$out"; then
    echo "ok:   A2: alpd armed the restart, so its page says the archive opens by itself"
else
    echo "FAIL: A2: alpd armed the restart, so its page says the archive opens by itself ($(grep -hE '^S4-(ARMED-LOG|POWER-MSG|A2-SHUTDOWN) ' <<<"$out_a2"$'\n'"$out" | head -3 | tr '\n' ' '))" >&2
    fail=1
fi
refuse "A2: alpd's shutdown line does not say the restart asks for the password" '^S4-A2-SHUTDOWN .*opens-by-itself no|^S4-ARMED-LOG no' "$out_a2"$'\n'"$out"

# Part C: Start over on the encrypted copy (same stick and disks). It ends
# with alpd's own restart, which stops QEMU (-no-reboot) before the probe
# ends, so the whole console is read from a copy.
read -r -d '' guest <<GUEST || true
$common
# A third disk, not the pool's: GPT, one ext4 partition, a marker file.
o=\$(basename "\$(readlink -f /dev/disk/by-id/virtio-ALPOTHER09)")
blockdev --setrw "/dev/\$o"
printf 'label: gpt\n,,L\n' | sfdisk -q "/dev/\$o" >/dev/null 2>&1
udevadm settle
op=\$(lsblk -nrpo NAME,TYPE "/dev/\$o" | awk '\$2 == "part" { print \$1 }' | head -1)
blockdev --setrw "/dev/\$o"; blockdev --setrw "\$op"
mkfs.ext4 -q -F -L s4other "\$op"
mkdir -p /run/s4-o
mount "\$op" /run/s4-o && echo s4-other >/run/s4-o/mark.txt && sync && umount /run/s4-o
other_facts() {
    local table mark
    table=\$(sfdisk -d "/dev/\$o" 2>/dev/null | grep -vE '^(device|sector-size):' | sha256sum | cut -c1-16)
    mark=\$(mount -o ro "\$op" /run/s4-o 2>/dev/null && cat /run/s4-o/mark.txt; umount /run/s4-o 2>/dev/null || true)
    echo "S4-OTHER-\$1 \$table \$(sfdisk --disk-id "/dev/\$o") \$(sfdisk --part-uuid "/dev/\$o" 1) \$mark"
}
other_facts BEFORE
# The backup's two LUKS2 headers (32 KiB) with the key slot area as it is
# on the raw disk now, at the partition's old start (sectors). Read past the
# page cache: the whole disk's cache does not see what cryptsetup wrote
# through the partition, so a buffered read can show the erased key slots.
comb() {
    local size start
    size=\$(stat -c %s "/run/s4-hdr-\$1"); start=\$(cat "/run/s4-start-\$1")
    { head -c 32768 "/run/s4-hdr-\$1"
      dd if="/dev/\$1" bs=1M iflag=direct,skip_bytes,count_bytes skip=\$((start * 512)) count="\$size" status=none | tail -c +32769; } >/run/s4-comb
    cryptsetup open --test-passphrase --key-file=/run/s4-key /run/s4-comb >/dev/null 2>&1
}
# After A3's unplanned stop the index waits for the password (ADR 0038).
sleep 20
mountpoint -q /var/lib/alp-index && echo "S4-C-INDEX open" || echo "S4-C-INDEX locked"
mountpoint -q /var/lib/alp-pool/files && echo "S4-C-POOL open" || echo "S4-C-POOL locked"
echo "S4-SIGNIN \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/console/signin" -d '{"password":"$pw"}')"
wait_files
# Header backups of both members, and the key (tmpfs only, never shown):
# each backup opens its member's key material before the reset, also when
# its key slot area is read back from the raw disk (the offsets are right).
cp /var/lib/alp-index/keys/pool.key /run/s4-key
for d in "\$d1" "\$d2"; do
    p=\$(member "\$d")
    cat "/sys/class/block/\$(basename "\$p")/start" >"/run/s4-start-\$d"
    cryptsetup luksHeaderBackup "\$p" --header-backup-file "/run/s4-hdr-\$d"
    cryptsetup open --test-passphrase --key-file=/run/s4-key "/run/s4-hdr-\$d" && echo "S4-HDR-PRE opens"
    comb "\$d" && echo "S4-COMB-PRE opens"
done
echo "S4-NOFLAG \$(c -o /run/s4-body -w '%{http_code}' -X POST "\$A/reset/confirm" -d '{"password":"$pw"}') \$(grep -o '"key":"[a-z._]*"' /run/s4-body | head -1)"
echo "S4-NOFLAG-RESET \$(c -o /run/s4-body -w '%{http_code}' -X POST "\$A/reset" -d '{"password":"$pw"}') \$(grep -o '"key":"[a-z._]*"' /run/s4-body | head -1)"
[ -e /var/lib/alp/pool.toml ] && mountpoint -q /var/lib/alp-pool/files && echo "S4-NOFLAG-KEPT yes"
r=\$(c -X POST "\$A/reset/confirm" -d '{"password":"$pw","erase_archive":true}')
t=\$(grep -o '"confirm": *"[0-9a-f]*"' <<<"\$r" | grep -o '[0-9a-f]\{16,\}')
echo "S4-CONFIRM-ERASES \$(grep -o '"erases": *\[[^]]*\]' <<<"\$r")"
echo "S4-CONFIRM-MISSING \$(grep -o '"missing": *\[[^]]*\]' <<<"\$r")"
echo "S4-RESET \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/reset" -d "{\\"password\\":\\"$pw\\",\\"confirm\\":\\"\$t\\",\\"erase_archive\\":true}")"
rj=
for _ in \$(seq 900); do
    # A failed job's "error" is an object: the match steps over it.
    rj=\$(st | grep -o '"job": *{[^{}]*\("error": *{[^}]*}[^{}]*\)\?"id": *"reset"[^}]*}' | head -1)
    grep -qE '"state": *"(done|failed)"|"step": *"restarting"' <<<"\$rj" && break
    sleep 1
done
echo "S4-RESET-JOB \$rj"
journalctl -b -o cat --no-pager | grep -E 'alpd: .*reset|ALP-JOB reset|alp-live:' | tail -n 20 | sed 's/^/S4-RESET-LOG /'
# What holds the pool's mapping when the close is refused (seen 2026-12-22).
if grep -q 'still in use' <<<"\$rj"; then
    # A folder detached with "umount --lazy" keeps the disks open but is in
    # no mountinfo: name who detached it and who still holds it. The photo
    # service's user manager must be down by now; alpd must not have started it.
    { systemctl show -p Id -p ActiveState user@50000.service alp-immich.service alp-immich-images.service alp-live-archive.service | paste -sd' '
      journalctl -b -o short-monotonic --no-pager | grep -E 'the photo service was not running|(Started|Stopped|Stopping|Starting) (user@50000|alp-immich|alp-live-archive)' | tail -n 12
      journalctl -b -o cat --no-pager | grep -E 'was busy; detached|could not be detached|home is busy' | tail -n 5
      ids=" \$(cat /proc/[0-9]*/mountinfo 2>/dev/null | cut -d' ' -f1 | sort -u | tr '\\n' ' ')"
      # Open files are read from fdinfo (never reopened: a FIFO would block);
      # a current folder has no fdinfo, so that folder is opened.
      for l in /proc/[0-9]*/cwd /proc/[0-9]*/fd/*; do
          t=\$(readlink "\$l" 2>/dev/null) || continue
          [[ \$t == /* && \$t != /memfd:* && \$t != /dmabuf:* ]] || continue
          p=\${l#/proc/}
          p=\${p%%/*}
          if [[ \$l == */cwd ]]; then
              m=\$({ exec 9<"\$l/" && awk '\$1 == "mnt_id:" { print \$2 }' "/proc/\$BASHPID/fdinfo/9"; } 2>/dev/null)
          else
              m=\$(awk '\$1 == "mnt_id:" { print \$2 }' "/proc/\$p/fdinfo/\${l##*/}" 2>/dev/null)
          fi
          [[ -n \$m && \$ids != *" \$m "* ]] || continue
          echo "detached-hold \$p \$(tr '\\0' ' ' <"/proc/\$p/cmdline" 2>/dev/null | head -c 80) -> \$t"
      done
      # No holder at all: the kernel may still be writing the file system out.
      ls -d /sys/fs/btrfs/*-*; grep -E '^(Dirty|Writeback):' /proc/meminfo
      ps -eo pid,uid,stat,wchan:24,comm | awk '\$3 ~ /^[DZ]/ || \$2 == 50000 || (\$2 > 50000 && \$2 < 54097)' | head -n 12 | sed 's/^/proc /'
      for h in /sys/class/block/dm-*/holders/*; do [ -e "\$h" ] && echo "holder \$h"; done
      dmsetup info -c 2>&1
      grep -E 'alp-pool|/run/alp/pool|alp-index|alp-user' /proc/self/mountinfo
      for p in /proc/[0-9]*; do
          grep -qE 'alp-pool|/run/alp/pool' "\$p/mountinfo" 2>/dev/null && echo "ns-holds \$(basename "\$p") \$(tr '\\0' ' ' <"\$p/cmdline" | head -c 120)"
          ls -l "\$p/fd" 2>/dev/null | grep -E 'alp-pool|dm-' | sed "s|^|fd \$(basename "\$p") |"
      done
    } 2>&1 | head -n 95 | sed 's/^/S4-HOLD /'
fi
for d in "\$d1" "\$d2"; do
    echo "S4-AFTER-PARTS \$(lsblk -nrpo NAME,TYPE "/dev/\$d" | awk '\$2 == "part"' | wc -l)"
    p=\$(lsblk -nrpo NAME,TYPE "/dev/\$d" | awk '\$2 == "part" { print \$1 }' | head -1)
    echo "S4-AFTER-FS \$(blkid -p -o value -s TYPE "\$p" 2>/dev/null) \$(blkid -p -o value -s LABEL "\$p" 2>/dev/null)"
done
[ -e /var/lib/alp/pool.toml ] && echo "S4-RECORD kept" || echo "S4-RECORD gone"
echo "S4-KEYS-DESTROYED \$(journalctl -b -o cat --no-pager | grep -c 'key slots destroyed (cryptsetup erase)')"
other_facts AFTER
# Last (alpd restarts about 8 s after "restarting"; a cut run fails as
# "did not finish", never passes).
for d in "\$d1" "\$d2"; do
    comb "\$d" && echo "S4-COMB-POST opens" || echo "S4-COMB-POST no"
done
rm -f /run/s4-key /run/s4-hdr-* /run/s4-comb
echo "S4-C-END"
sleep 600
GUEST
status=0
args="-drive if=none,id=m1,format=raw,file=$work/enc-1.raw -device virtio-blk-pci,drive=m1,serial=ALPDATA07"
args+=" -drive if=none,id=m2,format=raw,file=$work/enc-2.raw -device virtio-blk-pci,drive=m2,serial=ALPDATA08"
truncate -s 2G "$work/other.raw"
args+=" -drive if=none,id=m3,format=raw,file=$work/other.raw -device virtio-blk-pci,drive=m3,serial=ALPOTHER09"
ALP_OVERLAY="$work/stick-enc.qcow2" ALP_DISK_SERIAL=ALPSTICK04 ALP_RAM=${ALP_RAM:-4G} ALP_QEMU_ARGS="$args" ALP_PROBE_DELAY=10 \
    ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <<<"$guest") | base64 -d | bash\"" ALP_SERIAL_COPY="$work/c.log" \
    "$here/run-vm.sh" "$image" 1200 >"$work/c.out" 2>&1 || status=$?
out=$(tr -d '\r' <"$work/c.log" 2>/dev/null | grep -E '^S4-' || true)
echo "$out"
if grep -qF -- "$pw" "$work/c.log" "$work/c.out" 2>/dev/null; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
grep -q '^S4-C-END' <<<"$out" || { tail -n 40 "$work/c.out"; echo "FAIL: T-SCREEN-04 (part C did not finish)" >&2; exit 1; }
expect "C: after an unplanned stop the index waits for the password" '^S4-C-INDEX locked' "$out"
expect "C: after an unplanned stop the archive stays closed" '^S4-C-POOL locked' "$out"
expect "C: keeping a pool with no recovery words is refused (confirm)" '^S4-NOFLAG 409 "key":"reset.keep_unopenable"' "$out"
expect "C: keeping a pool with no recovery words is refused (reset)" '^S4-NOFLAG-RESET 409 "key":"reset.keep_unopenable"' "$out"
expect "C: the refused keep changed nothing" '^S4-NOFLAG-KEPT yes' "$out"
expect "C: Start over with the warning is accepted" '^S4-RESET 202$' "$out"
expect "C: the reset erased both disks and restarts" '^S4-RESET-JOB .*"step": *"restarting"' "$out"
expect "C: the job names what happened to the disks" '^S4-RESET-JOB .*were erased and are now empty exFAT disks' "$out"
if [[ $(grep -c '^S4-AFTER-PARTS 1$' <<<"$out") == 2 ]]; then
    echo "ok:   C: each disk has one partition"
else
    echo "FAIL: C: each disk has one partition" >&2; fail=1
fi
if [[ $(grep -c '^S4-AFTER-FS exfat Photos$' <<<"$out") == 2 ]]; then
    echo "ok:   C: each disk is an empty exFAT disk named Photos"
else
    echo "FAIL: C: each disk is an empty exFAT disk named Photos" >&2; fail=1
fi
expect "C: the last warning names both disks" '^S4-CONFIRM-ERASES "erases": *\["[^"]+", *"[^"]+"\]$' "$out"
expect "C: the last warning misses no disk" '^S4-CONFIRM-MISSING "missing": *\[\]$' "$out"
if [[ $(grep -c '^S4-HDR-PRE opens$' <<<"$out") == 2 && $(grep -c '^S4-COMB-PRE opens$' <<<"$out") == 2 ]]; then
    echo "ok:   C: before the reset, header backups open both disks' key material"
else
    echo "FAIL: C: before the reset, header backups open both disks' key material" >&2; fail=1
fi
expect "C: alpd destroyed both disks' key slots" '^S4-KEYS-DESTROYED 2$' "$out"
if [[ $(grep -c '^S4-COMB-POST no$' <<<"$out") == 2 ]]; then
    echo "ok:   C: after the reset, no header backup opens what is left on the disks"
else
    echo "FAIL: C: after the reset, no header backup opens what is left on the disks" >&2; fail=1
fi
before=$(sed -n 's/^S4-OTHER-BEFORE //p' <<<"$out")
after=$(sed -n 's/^S4-OTHER-AFTER //p' <<<"$out")
if [[ $before =~ ^[0-9a-f]{16}\ [^\ ]+\ [^\ ]+\ s4-other$ && $after == "$before" ]]; then
    echo "ok:   C: the third disk's partition table, PARTUUID and file are unchanged"
else
    echo "FAIL: C: the third disk's partition table, PARTUUID and file are unchanged (before '$before', after '$after')" >&2; fail=1
fi
expect "C: the pool record is gone" '^S4-RECORD gone' "$out"
# The reset's restart stops the probe too, so the runner may see the probe end
# (status 0) while the shutdown runs: the shutdown having begun after the
# checks counts as the restart.
if { (( status != 0 )) && grep -q 'reboot: Restarting system' "$work/c.log"; } ||
    sed -n '/^S4-C-END/,$p' "$work/c.log" | grep -q 'Stopped target .*Graphical Interface'; then
    echo "ok:   C: the computer restarted by itself after Start over"
else
    tail -n 40 "$work/c.out"; echo "FAIL: C: no restart after Start over (runner status $status)" >&2; fail=1
fi

fi

if [[ $half != enc ]]; then
# Part B: not encrypted (files kept unlocked, a console password).
truncate -s 24G "$work/plain-1.raw" "$work/plain-2.raw"
read -r -d '' guest <<GUEST || true
$common
echo "S4-PW \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/password/setup" -d '{"password":"$pw","protection":"console"}')"
make_mirror
pool_facts
echo s4-plain > /var/lib/alp-pool/files/s4-mark.txt && sync && echo "S4-MARK written"
st | grep -o '"encrypted":[a-z]*' | head -1 | sed 's/^/S4-STATE /'
journalctl -b -o cat --no-pager | grep -iE 'pool|ALP-STO|ALP-INST' | tail -8 | sed 's/^/S4-LOG /'
# ADR 0024: a wrong kept time, a year ahead. This computer's clock works, so
# the next start must not take it (B2). alpd is stopped first: it would write
# the right time over it.
systemctl stop alpd.service
echo \$(( \$(date -u +%s) + 31536000 )) > /var/lib/alp/live/last-time && sync && echo "S4-AHEAD written"
GUEST
run plain B "$guest" 1200
expect "B: a kept time a year ahead is written" '^S4-AHEAD written' "$out"
expect "B: a console password is set on the stick" '^S4-PW 200' "$out"
expect "B: the plan erases both disks" '^S4-ERASES 2$' "$out"
expect "B: the plan makes a mirror" '^S4-PROFILE "data_profile":"raid1"' "$out"
expect "B: the start is accepted" '^S4-START 202$' "$out"
expect "B: both disks are prepared for the pool" '^S4-JOB "result":"ok"' "$out"
mirror_checks B "$out"
expect "B: the chosen disks are not encrypted" '^S4-MEMBER plain' "$out"
refuse "B: no chosen disk is LUKS or missing" '^S4-MEMBER (luks|none)' "$out"
if [[ $(grep -c '^S4-IN-POOL partition' <<<"$out") == 2 ]]; then
    echo "ok:   B: the pool's devices are the two chosen disks' partitions"
else
    echo "FAIL: B: the pool's devices are the two chosen disks' partitions" >&2; fail=1
fi
expect "B: the state says not encrypted" '^S4-STATE "encrypted":false' "$out"
expect "B: a file is written" '^S4-MARK written' "$out"

# Part B2: restart; the plain pool opens and mounts again.
read -r -d '' guest <<GUEST || true
$common
echo "S4-SIGNIN \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/console/signin" -d '{"password":"$pw"}')"
wait_files
pool_facts
grep -qx s4-plain /var/lib/alp-pool/files/s4-mark.txt && echo "S4-MARK intact" || echo "S4-MARK lost"
cat /run/alp/archive-open-error 2>/dev/null | sed 's/^/S4-OPEN-ERROR /'
journalctl -b -o cat --no-pager | grep -c 'clock: moved from' | sed 's/^/S4-CLOCK-MOVED /'
GUEST
run plain B2 "$guest" 900
expect "B2: a working clock does not take the kept time" '^S4-CLOCK-MOVED 0$' "$out"
mirror_checks B2 "$out"
if [[ $(grep -c '^S4-IN-POOL partition' <<<"$out") == 2 ]]; then
    echo "ok:   B2: the pool's devices are still the two partitions"
else
    echo "FAIL: B2: the pool's devices are still the two partitions" >&2; fail=1
fi
expect "B2: the file is intact" '^S4-MARK intact' "$out"

# Part D: Start over on the plain copy, keeping the archive (the default).
# Like C it ends with alpd's own restart.
read -r -d '' guest <<GUEST || true
$common
disk_facts() {
    for d in "\$d1" "\$d2"; do
        p=\$(member "\$d")
        echo "S4-DISK-\$1 \$d \$(sfdisk -d "/dev/\$d" 2>/dev/null | grep -vE '^(device|sector-size):' | sha256sum | cut -c1-16) \$(blkid -p -s PARTUUID -o value "\$p") \$(blkid -p -s TYPE -o value "\$p") \$(blkid -p -s UUID -o value "\$p") \$(blkid -p -s LABEL -o value "\$p")"
    done
}
echo "S4-SIGNIN \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/console/signin" -d '{"password":"$pw"}')"
wait_files
disk_facts BEFORE
r=\$(c -X POST "\$A/reset/confirm" -d '{"password":"$pw"}')
t=\$(grep -o '"confirm": *"[0-9a-f]*"' <<<"\$r" | grep -o '[0-9a-f]\{16,\}')
echo "S4-KEEP-ERASES \$(grep -o '"erases": *\[[^]]*\]' <<<"\$r")"
echo "S4-KEEP-RESET \$(c -o /dev/null -w "%{http_code}" -X POST "\$A/reset" -d "{\\"password\\":\\"$pw\\",\\"confirm\\":\\"\$t\\"}")"
rj=
for _ in \$(seq 600); do
    # A failed job's "error" is an object: the match steps over it.
    rj=\$(st | grep -o '"job": *{[^{}]*\("error": *{[^}]*}[^{}]*\)\?"id": *"reset"[^}]*}' | head -1)
    grep -qE '"state": *"(done|failed)"|"step": *"restarting"' <<<"\$rj" && break
    sleep 1
done
echo "S4-KEEP-JOB \$rj"
st | tr -d '\n' | grep -o '"lock": *{[^}]*}' | head -1 | sed 's/^/S4-KEEP-LOCK /'
[ -e /var/lib/alp/pool.toml ] && echo "S4-KEEP-RECORD kept" || echo "S4-KEEP-RECORD gone"
disk_facts AFTER
btrfs device scan >/dev/null 2>&1 || true
mkdir -p /run/s4-k
if mount -o ro,subvol=@archive "\$(member "\$d1")" /run/s4-k; then
    grep -qx s4-plain /run/s4-k/s4-mark.txt && echo "S4-KEEP-MARK intact" || echo "S4-KEEP-MARK lost"
    umount /run/s4-k
else
    echo "S4-KEEP-MARK no-mount"
fi
echo "S4-D-END"
sleep 600
GUEST
status=0
args="-drive if=none,id=m1,format=raw,file=$work/plain-1.raw -device virtio-blk-pci,drive=m1,serial=ALPDATA07"
args+=" -drive if=none,id=m2,format=raw,file=$work/plain-2.raw -device virtio-blk-pci,drive=m2,serial=ALPDATA08"
ALP_OVERLAY="$work/stick-plain.qcow2" ALP_DISK_SERIAL=ALPSTICK04 ALP_RAM=${ALP_RAM:-4G} ALP_QEMU_ARGS="$args" ALP_PROBE_DELAY=10 \
    ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <<<"$guest") | base64 -d | bash\"" ALP_SERIAL_COPY="$work/d.log" \
    "$here/run-vm.sh" "$image" 1200 >"$work/d.out" 2>&1 || status=$?
out=$(tr -d '\r' <"$work/d.log" 2>/dev/null | grep -E '^S4-' || true)
echo "$out"
if grep -qF -- "$pw" "$work/d.log" "$work/d.out" 2>/dev/null; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
grep -q '^S4-D-END' <<<"$out" || { tail -n 40 "$work/d.out"; echo "FAIL: T-SCREEN-04 (part D did not finish)" >&2; exit 1; }
expect "D: the keep token names no disk to erase" '^S4-KEEP-ERASES "erases": *\[\]$' "$out"
expect "D: Start over without erase_archive is accepted" '^S4-KEEP-RESET 202$' "$out"
expect "D: the reset ran and restarts" '^S4-KEEP-JOB .*"step": *"restarting"' "$out"
expect "D: the job says both disks were kept" '^S4-KEEP-JOB .*were kept as they are, with every photo on them' "$out"
refuse "D: the job erased no disk" '^S4-KEEP-JOB .*(were erased|was erased)' "$out"
expect "D: setup comes back" '^S4-KEEP-LOCK "lock": *\{.*"state": *"setup"' "$out"
expect "D: the pool record is gone" '^S4-KEEP-RECORD gone' "$out"
before=$(sed -n 's/^S4-DISK-BEFORE //p' <<<"$out")
after=$(sed -n 's/^S4-DISK-AFTER //p' <<<"$out")
if [[ $(grep -c . <<<"$before") == 2 && $before =~ btrfs\ [0-9a-f-]{36}\ alp-pool && $after == "$before" ]]; then
    echo "ok:   D: both disks keep their partition table, PARTUUID, file system and label"
else
    echo "FAIL: D: both disks keep their partition table, PARTUUID, file system and label (before '$before', after '$after')" >&2; fail=1
fi
expect "D: the kept pool still mounts and the file is intact" '^S4-KEEP-MARK intact' "$out"
if { (( status != 0 )) && grep -q 'reboot: Restarting system' "$work/d.log"; } ||
    sed -n '/^S4-D-END/,$p' "$work/d.log" | grep -q 'Stopped target .*Graphical Interface'; then
    echo "ok:   D: the computer restarted by itself after Start over"
else
    tail -n 40 "$work/d.out"; echo "FAIL: D: no restart after Start over (runner status $status)" >&2; fail=1
fi

# Part E: an encrypted mirror on a new stick and new disks, kept by Start
# over. Like C and D it ends with alpd's own restart.
truncate -s 24G "$work/keep-1.raw" "$work/keep-2.raw"
read -r -d '' guest <<GUEST || true
$common
echo "S4-PW \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/password/setup" -d '{"password":"$pw"}')"
make_mirror
echo s4-kept > /var/lib/alp-pool/files/s4-mark.txt && sync
keep_key() { c -o /run/s4-body -w '%{http_code}' -X POST "\$A/reset/confirm" -d '{"password":"$pw"}'; echo " \$(grep -o '"key":"[a-z._]*"' /run/s4-body | head -1)"; }
# Review B1: alpd sees no member connected (their by-partuuid links moved
# aside, nothing on the disks touched): an encrypted pool it cannot look at.
mkdir -p /run/s4-hide
for d in "\$d1" "\$d2"; do
    u=\$(lsblk -no PARTUUID "\$(member "\$d")")
    mv "/dev/disk/by-partuuid/\$u" /run/s4-hide/
done
echo "S4-E-UNKNOWN \$(keep_key)"
mv /run/s4-hide/* /dev/disk/by-partuuid/
udevadm settle
echo "S4-E-NOWORDS \$(keep_key)"
# A stand-in for committed recovery words: a known passphrase (tmpfs only,
# never shown) in recovery slot 1 of both members, added with the pool key.
cp /var/lib/alp-index/keys/pool.key /run/s4-key
head -c 32 /dev/urandom | base64 -w0 >/run/s4-words
for d in "\$d1" "\$d2"; do
    cryptsetup luksAddKey --key-file=/run/s4-key --key-slot 1 --pbkdf pbkdf2 --pbkdf-force-iterations 1000 "\$(member "\$d")" /run/s4-words && echo "S4-E-SLOT added"
done
rm -f /run/s4-key
# The password typed above gets its own key slot on both members in the
# background (ADR 0041), one after the other: done before the headers are
# compared, or the reset cuts it off between the two.
for d in "\$d1" "\$d2"; do
    pwslot=no
    for _ in \$(seq 120); do
        cryptsetup luksDump "\$(member "\$d")" | grep -qE '^ +[34]: luks2' && { pwslot=yes; break; }
        sleep 1
    done
    echo "S4-E-PWSLOT \$pwslot"
done
hdr() {
    for d in "\$d1" "\$d2"; do
        rm -f /run/s4-h
        cryptsetup luksHeaderBackup "\$(member "\$d")" --header-backup-file /run/s4-h
        echo "S4-E-HDR-\$1 \$d \$(sha256sum </run/s4-h | cut -c1-16)"
    done
    rm -f /run/s4-h
}
hdr BEFORE
r=\$(c -X POST "\$A/reset/confirm" -d '{"password":"$pw"}')
t=\$(grep -o '"confirm": *"[0-9a-f]*"' <<<"\$r" | grep -o '[0-9a-f]\{16,\}')
echo "S4-E-RESET \$(c -o /dev/null -w "%{http_code}" -X POST "\$A/reset" -d "{\\"password\\":\\"$pw\\",\\"confirm\\":\\"\$t\\"}")"
rj=
for _ in \$(seq 600); do
    # A failed job's "error" is an object: the match steps over it.
    rj=\$(st | grep -o '"job": *{[^{}]*\("error": *{[^}]*}[^{}]*\)\?"id": *"reset"[^}]*}' | head -1)
    grep -qE '"state": *"(done|failed)"|"step": *"restarting"' <<<"\$rj" && break
    sleep 1
done
echo "S4-E-JOB \$rj"
st | tr -d '\n' | grep -o '"lock": *{[^}]*}' | head -1 | sed 's/^/S4-E-LOCK /'
[ -e /var/lib/alp/pool.toml ] && echo "S4-E-RECORD kept" || echo "S4-E-RECORD gone"
hdr AFTER
for d in "\$d1" "\$d2"; do
    cryptsetup open --test-passphrase --key-slot 1 --key-file=/run/s4-words "\$(member "\$d")" && echo "S4-E-OPENS yes" || echo "S4-E-OPENS no"
done
rm -f /run/s4-words
echo "S4-E-END"
sleep 600
GUEST
status=0
args="-drive if=none,id=m1,format=raw,file=$work/keep-1.raw -device virtio-blk-pci,drive=m1,serial=ALPDATA07"
args+=" -drive if=none,id=m2,format=raw,file=$work/keep-2.raw -device virtio-blk-pci,drive=m2,serial=ALPDATA08"
ALP_OVERLAY="$work/stick-keep.qcow2" ALP_DISK_SERIAL=ALPSTICK04 ALP_RAM=${ALP_RAM:-4G} ALP_QEMU_ARGS="$args" ALP_PROBE_DELAY=10 \
    ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <<<"$guest") | base64 -d | bash\"" ALP_SERIAL_COPY="$work/e.log" \
    "$here/run-vm.sh" "$image" 1500 >"$work/e.out" 2>&1 || status=$?
out=$(tr -d '\r' <"$work/e.log" 2>/dev/null | grep -E '^S4-' || true)
echo "$out"
if grep -qF -- "$pw" "$work/e.log" "$work/e.out" 2>/dev/null; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
grep -q '^S4-E-END' <<<"$out" || { tail -n 40 "$work/e.out"; echo "FAIL: T-SCREEN-04 (part E did not finish)" >&2; exit 1; }
expect "E: an encrypting password is set on the stick" '^S4-PW 200' "$out"
expect "E: the start is accepted" '^S4-START 202$' "$out"
expect "E: the pool is mounted" '^S4-FILES yes' "$out"
expect "E: keeping a pool alpd cannot look at is refused" '^S4-E-UNKNOWN 409 "key":"reset.keep_unknown"' "$out"
expect "E: keeping a pool with no recovery words is refused" '^S4-E-NOWORDS 409 "key":"reset.keep_unopenable"' "$out"
if [[ $(grep -c '^S4-E-SLOT added$' <<<"$out") == 2 ]]; then
    echo "ok:   E: both members got the stand-in recovery slot"
else
    echo "FAIL: E: both members got the stand-in recovery slot" >&2; fail=1
fi
refuse "E: the typed password has its key slot on both members" '^S4-E-PWSLOT no' "$out"
expect "E: Start over keeping the archive is accepted" '^S4-E-RESET 202$' "$out"
expect "E: the reset ran and restarts" '^S4-E-JOB .*"step": *"restarting"' "$out"
expect "E: the job says the disks open with the recovery words" '^S4-E-JOB .*were kept as they are, with every photo on them; they open again only with the archive' "$out"
expect "E: setup comes back" '^S4-E-LOCK "lock": *\{.*"state": *"setup"' "$out"
expect "E: the pool record is gone" '^S4-E-RECORD gone' "$out"
before=$(sed -n 's/^S4-E-HDR-BEFORE //p' <<<"$out")
after=$(sed -n 's/^S4-E-HDR-AFTER //p' <<<"$out")
if [[ $(grep -c . <<<"$before") == 2 && $after == "$before" ]]; then
    echo "ok:   E: both members' LUKS headers and key slots are unchanged"
else
    echo "FAIL: E: both members' LUKS headers and key slots are unchanged (before '$before', after '$after')" >&2; fail=1
fi
if [[ $(grep -c '^S4-E-OPENS yes$' <<<"$out") == 2 ]]; then
    echo "ok:   E: both kept members still open with the recovery slot"
else
    echo "FAIL: E: both kept members still open with the recovery slot" >&2; fail=1
fi
if { (( status != 0 )) && grep -q 'reboot: Restarting system' "$work/e.log"; } ||
    sed -n '/^S4-E-END/,$p' "$work/e.log" | grep -q 'Stopped target .*Graphical Interface'; then
    echo "ok:   E: the computer restarted by itself after Start over"
else
    tail -n 40 "$work/e.out"; echo "FAIL: E: no restart after Start over (runner status $status)" >&2; fail=1
fi

fi

(( fail == 0 )) || { echo "FAIL: T-SCREEN-04 ($half)" >&2; exit 1; }
echo "PASS: T-SCREEN-04 ($half)"
