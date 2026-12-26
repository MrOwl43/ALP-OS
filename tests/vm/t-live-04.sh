#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-LIVE-04 (task T08): "Delete everything and start over" (POST live/reset)
# and cancelling an archive that is being made (POST live/archive/cancel).
# docs/plans/live-alpha-api.md (reset, archive/cancel); ADR 0014, ADR 0016.
#
# Disks: the stick (overlay of the image), the computer's disk (virtio, one
# ext4 partition, must stay byte-for-byte unchanged) and an EXTERNAL disk
# (usb-storage, one ext4 partition) that holds a file of the user's own,
# `keep-me.txt`, inside `ALPArchive/`. A second one is put at the disk's top
# once the archive is open: an encrypted archive is only made on a disk with
# no files of its own there (archive.needs_whole, owner 2026-12-12).
#
# Boot 1 (one guest script, ok:/FAIL: lines):
#   password setup (level 3, encrypted index);
#   archive/create, then at once archive/cancel: the job ends "cancelled",
#     archive.state is "none", no ALPArchive data is left, the user's files
#     are unchanged, the disk is read-only again;
#   archive/create again: the archive opens; a test file is written;
#   reset with a wrong password: 403, nothing deleted;
#   reset with "erase_archive", the right password and the last-chance token
#     (reset/confirm): 202, job "reset" ends "done"; lock.state "setup",
#     archive.state "none"; then the computer restarts by itself (alpd's
#     power.restart job; owner's 0.2.89 report), which ends this boot.
# Boot 2 (same stick, after that restart): starts at setup (nothing was
#   remembered); the index partition holds no LUKS header any more; the
#   stick keeps no index or archive config, no maintenance password, no
#   "setup finished" mark and no preferences; no key file (password.conf,
#   recovery.conf, recovery.conf.new) is left on the disk after cancel or
#   reset; ALPArchive's own files are gone, the user's files stay.
# Boot 3 (a new stick, level 1 "no password", ADR 0016): a marker written
#   into the plain index (where the gallery database lives), then reset:
#   the job erases the partition for real (a full overwrite, named in the
#   result), then the computer restarts by itself.
# Boot 4 (that stick): starts at setup, and the marker cannot be found
#   anywhere on the raw partition (owner, 2026-11-03).
# Always: the computer's disk is unchanged.
#
# Usage: tests/vm/t-live-04.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
# shellcheck disable=SC1091
. "$here/../lib/qa.sh"
image=${1:?usage: t-live-04.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }

work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-live-04.XXXXXX)
trap 'rm -rf "$work"' EXIT
pw=alpha-test-password-1
ext_uuid=4a1d2b3c-0000-4000-8000-0000000004e1
int_uuid=4a1d2b3c-0000-4000-8000-0000000004a1

# The computer's disk: a small GPT disk with one ext4 partition.
internal="$work/internal.raw"
truncate -s 1G "$internal"
sfdisk -q "$internal" <<SFDISK
label: gpt
start=2048, size=2000000, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, uuid=$int_uuid
SFDISK
mkfs.ext4 -q -F -E offset=$((2048 * 512)) "$internal" $((2000000 / 2))k
before=$(sha256sum "$internal" | cut -d' ' -f1)

# The external disk: sparse 24 GiB, one ext4 partition with the user's files.
external="$work/external.raw"
truncate -s 24G "$external"
sfdisk -q "$external" <<SFDISK
label: gpt
start=2048, size=46137344, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, uuid=$ext_uuid
SFDISK
mkdir -p "$work/seed/ALPArchive"
echo keep-inside >"$work/seed/ALPArchive/keep-me.txt"
mkfs.ext4 -q -F -d "$work/seed" -E offset=$((2048 * 512)) "$external" $((46137344 / 2))k

args="-drive if=virtio,format=raw,file=$internal -drive if=none,id=ext,format=raw,file=$external -device qemu-xhci -device usb-storage,drive=ext"
export ALP_OVERLAY="$work/stick.qcow2"

# Runs in the guest as root; ok:/FAIL: lines between RST-BEGIN/END.
read -r -d '' guest <<GUEST || true
set -u
A=http://127.0.0.1:8411/api/v1/live
c() { curl --unix-socket /run/alp/api/console.sock -s -m 90 -b /run/rst-jar -c /run/rst-jar -H 'Origin: http://127.0.0.1:8411' -H 'Content-Type: application/json' "\$@"; }
code() { curl --unix-socket /run/alp/api/console.sock -s -m 90 -o /run/rst-body -w '%{http_code}' -b /run/rst-jar -c /run/rst-jar -H 'Origin: http://127.0.0.1:8411' -H 'Content-Type: application/json' "\$@"; }
ok() { echo "ok:   \$1"; }
bad() { echo "FAIL: \$1"; }
# The archive job's block in live/state: "job":{... "id":"archive.create", ... "state":"…"}.
job() { c \$A/state | grep -o '"job": *{[^}]*"id": *"archive.create"[^}]*}' | head -1; }
# live/state as one line for the host to check with jq (serde_json sorts
# keys, so archive.state comes after the nested job and place objects).
snap() { echo "SNAP-\$1 \$(c \$A/state | tr -d '\n')"; }
lstate() { c \$A/state | grep -o '"lock": *{[^}]*}' | grep -o '"state": *"[a-z_]*"' | head -1; }
ext() { lsblk -nrpo NAME,PARTUUID | awk -v u=$ext_uuid 'tolower(\$2)==u{print \$1}' | head -1; }
# Look at the external disk read-only, from a private mount point.
peek() { mkdir -p /run/rst-peek; mount -o ro "\$(ext)" /run/rst-peek 2>/dev/null || mount -o ro,norecovery "\$(ext)" /run/rst-peek; }
unpeek() { umount /run/rst-peek 2>/dev/null || true; }
# "Start over" that erases the archive too (owner 2026-12-21: kept unless
# chosen), with the single-use last-chance token (review S1).
reset_all() { # password
  t=\$(c -X POST \$A/reset/confirm -d "{\\"password\\":\\"\$1\\",\\"erase_archive\\":true}" | grep -o '"confirm": *"[0-9a-f]*"' | grep -o '[0-9a-f]\{16,\}')
  code -X POST \$A/reset -d "{\\"password\\":\\"\$1\\",\\"confirm\\":\\"\$t\\",\\"erase_archive\\":true}"
}
# Wait (up to 60 s) for alpd's own restart after a reset: its power job.
restarts() {
  for i in \$(seq 60); do c \$A/state | grep -q '"id": *"power.restart"' && return 0; sleep 1; done
  return 1
}
# The wrapped master keys are the most sensitive files on the disk.
nokeys() {
  left=
  for f in password.conf recovery.conf recovery.conf.new gocryptfs.conf; do
    [ -e "/run/rst-peek/ALPArchive/\$f" ] && left="\$left \$f"
  done
  [ -z "\$left" ] && ok "no archive key files on the disk \$1" || bad "key files left \$1:\$left"
}
echo RST-BEGIN

[ "\$(code -X POST \$A/password/setup -d '{"password":"$pw"}')" = 200 ] && ok "password setup" || bad "password setup: \$(cat /run/rst-body)"

# 1. Cancel while the archive is being made (the disk checks take seconds).
c -X POST \$A/archive/create -d '{"partuuid":"$ext_uuid","alp_password":"$pw"}' >/run/rst-create
r=\$(code -X POST \$A/archive/cancel -d '{}')
[ "\$r" = 202 ] && ok "cancel accepted while creating" || bad "cancel answered \$r: \$(cat /run/rst-body) (create: \$(cat /run/rst-create))"
j=
for i in \$(seq 60); do j=\$(job); echo "\$j" | grep -qE '"state": *"(cancelled|done|failed)"' && break; sleep 2; done
echo "\$j" | grep -q '"state": *"cancelled"' && ok "job ends cancelled" || bad "job did not end cancelled: \$j"
snap CANCELLED
d=\$(ext)
[ "\$(blockdev --getro "\$d" 2>/dev/null)" = 1 ] && ok "backup disk is read-only again after cancel" || bad "backup disk is writable after cancel (\$d)"
peek
[ ! -e /run/rst-peek/ALPArchive/data ] && [ ! -e /run/rst-peek/ALPArchive/data.partial ] && [ ! -e /run/rst-peek/ALPArchive/gocryptfs.conf ] \
  && ok "no archive left on the disk after cancel" || bad "archive files left after cancel: \$(ls -A /run/rst-peek/ALPArchive | tr '\n' ' ')"
nokeys "after cancel"
[ "\$(cat /run/rst-peek/ALPArchive/keep-me.txt)" = keep-inside ] \
  && ok "the user's file is unchanged after cancel" || bad "the user's file changed after cancel"
unpeek

# 2. Make the archive for real, then reset.
c -X POST \$A/archive/create -d '{"partuuid":"$ext_uuid","alp_password":"$pw"}' >/dev/null
for i in \$(seq 90); do mountpoint -q /var/lib/alp-pool/files && break; sleep 5; done
mountpoint -q /var/lib/alp-pool/files && ok "archive open after the second create" || bad "archive did not open: \$(job)"
# The mount comes before the create job ends; until it ends the state
# says "creating" (seen once in CI), so wait for the job before the snapshot.
for i in \$(seq 60); do c \$A/state | tr -d '\n' | grep -q '"state": *"creating"' || break; sleep 1; done
snap OPEN
echo reset-me > /var/lib/alp-pool/files/test.txt
echo keep-top > /run/alp/host/keep-me.txt && ok "a file of the user's own is beside the archive" || bad "could not write beside the archive"
sync
# What a reset must forget too: setup finished, and a preference.
c -X POST \$A/setup/progress -d '{"complete":true}' >/dev/null
c -X POST \$A/prefs -d '{"idle_lock_seconds":900}' >/dev/null
[ -e /var/lib/alp/live/setup-done ] && [ -e /var/lib/alp/live/prefs.json ] && [ -e /var/lib/alp/live/admin.pwd ] \
  && ok "setup mark, preferences and maintenance password are on the stick before the reset" \
  || bad "before the reset, missing: \$(ls /var/lib/alp/live 2>&1 | tr '\n' ' ')"

r=\$(code -X POST \$A/reset -d '{"password":"wrong-password-1"}')
[ "\$r" = 403 ] && ok "reset with a wrong password refused (403)" || bad "reset with a wrong password answered \$r"
mountpoint -q /var/lib/alp-pool/files && [ "\$(cat /var/lib/alp-pool/files/test.txt)" = reset-me ] \
  && ok "nothing deleted after the refused reset" || bad "archive gone after the refused reset"
# The wrong try counts with the back-off; wait it out before the right one.
sleep 3
r=\$(reset_all "$pw")
[ "\$r" = 202 ] && ok "reset with the right password started (202)" || bad "reset answered \$r: \$(cat /run/rst-body)"
# Polled every second: once everything is deleted the job stays running at
# step "restarting" for a few seconds, then alpd restarts the computer; the
# checks below are printed in that time.
rj=
for i in \$(seq 600); do
  rj=\$(c \$A/state | grep -o '"job": *{[^}]*"id": *"reset"[^}]*}' | head -1)
  echo "\$rj" | grep -qE '"state": *"(done|failed)"|"step": *"restarting"' && break
  sleep 1
done
echo "\$rj" | grep -q '"step": *"restarting"' && ok "reset job deleted everything (restarting)" || bad "reset job did not finish: \$rj"
# The cookie went with the console session; state is free to read.
lstate | grep -q '"setup"' && ok "lock.state is setup after reset" || bad "lock.state after reset: \$(lstate)"
snap RESET
grep -qE '/var/lib/alp-index|/var/lib/alp-pool' /proc/self/mountinfo && bad "index or archive still mounted" || ok "index and archive unmounted"
restarts && ok "the computer restarts by itself after the reset" || bad "no restart after the reset"
echo RST-END
# The restart ends this boot (the runner's QEMU has -no-reboot).
sleep 600
GUEST

# Boot 2, after alpd's restart: what the reset left on the stick and disks.
read -r -d '' guest2 <<GUEST || true
set -u
A=http://127.0.0.1:8411/api/v1/live
c() { curl --unix-socket /run/alp/api/console.sock -s -m 90 -H 'Origin: http://127.0.0.1:8411' -H 'Content-Type: application/json' "\$@"; }
ok() { echo "ok:   \$1"; }
bad() { echo "FAIL: \$1"; }
ext() { lsblk -nrpo NAME,PARTUUID | awk -v u=$ext_uuid 'tolower(\$2)==u{print \$1}' | head -1; }
echo CHK-BEGIN
for i in \$(seq 60); do c \$A/state >/dev/null && break; sleep 2; done
echo "STATE2 \$(c \$A/state | tr -d '\n')"
idx=\$(lsblk -nrpo NAME,PARTTYPE | awk 'toupper(\$2)=="A3E1C6B2-5B7E-4F0A-9C1D-6B2F0E8A4D11"{print \$1}' | head -1)
[ -b "\$idx" ] && ! cryptsetup isLuks "\$idx" && ok "index header is gone (no key slot left: password, TPM)" || bad "index \$idx still holds a LUKS header"
left=
for f in index.toml archive.toml admin.pwd admin.pwd.tmp setup-done setup-skipped prefs.json index-wipe-pending; do
  [ -e "/var/lib/alp/live/\$f" ] && left="\$left \$f"
done
[ -z "\$left" ] && ok "the stick keeps no config, password, setup mark or preferences of the old setup" || bad "left on the stick:\$left"
mkdir -p /run/rst-peek
mount -o ro "\$(ext)" /run/rst-peek 2>/dev/null || mount -o ro,norecovery "\$(ext)" /run/rst-peek
[ ! -e /run/rst-peek/ALPArchive/data ] && [ ! -e /run/rst-peek/ALPArchive/gocryptfs.conf ] && [ ! -e /run/rst-peek/ALPArchive/README.txt ] \
  && ok "ALPArchive's own files are gone" || bad "ALPArchive files left after reset: \$(ls -A /run/rst-peek/ALPArchive | tr '\n' ' ')"
keys=
for f in password.conf recovery.conf recovery.conf.new gocryptfs.conf; do
  [ -e "/run/rst-peek/ALPArchive/\$f" ] && keys="\$keys \$f"
done
[ -z "\$keys" ] && ok "no archive key files on the disk after reset" || bad "key files left after reset:\$keys"
[ "\$(cat /run/rst-peek/keep-me.txt)" = keep-top ] && [ "\$(cat /run/rst-peek/ALPArchive/keep-me.txt)" = keep-inside ] \
  && ok "the user's files stay after reset" || bad "the user's files were touched by reset"
umount /run/rst-peek 2>/dev/null || true
echo CHK-END
GUEST

b64=$(base64 -w0 <<<"$guest")
probe="-/bin/bash -c 'echo $b64 | base64 -d | bash'"
status=0
# This boot ends with alpd's own restart, which stops QEMU (-no-reboot)
# before the probe ends: the runner then reports an early exit and prints
# only the console's last lines, so the whole console is read from a copy.
ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe" ALP_PROBE_DELAY=15 ALP_QEMU_ARGS="$args" ALP_SERIAL_COPY="$work/boot1.log" \
    "$here/run-vm.sh" "$image" 900 >"$work/boot1.out" 2>&1 || status=$?
out=$(tr -d '\r' <"$work/boot1.log" 2>/dev/null || true)
res=$(sed -n '/RST-BEGIN/,/RST-END/p' <<<"$out" | grep -E '^(ok|FAIL):' || true)
echo "$res"
if ! grep -q 'RST-END' <<<"$out" || [[ -z $res ]]; then tail -n 40 "$work/boot1.out"; echo "FAIL: T-LIVE-04 boot 1" >&2; exit 1; fi
# The shutdown can end the probe first; the runner then stops QEMU (status 0)
# before the kernel's last line. A shutdown after the probe's own end mark ($3)
# counts as the restart (as in T-SCREEN-04). No pipe into grep -q: pipefail.
restarted() {
    if (( $1 != 0 )); then grep -q 'reboot: Restarting system' <<<"$2"
    else grep -q 'Stopped target .*Graphical Interface' <<<"$(sed -n "/^$3/,\$p" <<<"$2")"; fi
}
if restarted "$status" "$out" RST-END; then echo "ok:   the computer restarted by itself after the reset"
else tail -n 40 "$work/boot1.out"; echo "FAIL: T-LIVE-04 boot 1 did not end in a restart (runner status $status)" >&2; exit 1; fi

# Boot 2: the same stick, after the restart.
b64c=$(base64 -w0 <<<"$guest2")
status=0
out2=$(ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="-/bin/bash -c 'echo $b64c | base64 -d | bash'" ALP_PROBE_DELAY=15 ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 600 2>&1) || status=$?
res2=$(sed -n '/CHK-BEGIN/,/CHK-END/p' <<<"$out2" | tr -d '\r' | grep -E '^(ok|FAIL):' || true)
echo "$res2"
if (( status != 0 )) || ! grep -q 'CHK-END' <<<"$out2"; then tail -n 40 <<<"$out2"; echo "FAIL: T-LIVE-04 boot 2" >&2; exit 1; fi

# Boot 3: a new stick at level 1; its plain index is erased for real.
marker="ALP-T-LIVE-04-MARKER-$RANDOM$RANDOM"
read -r -d '' guest3 <<GUEST || true
set -u
A=http://127.0.0.1:8411/api/v1/live
c() { curl --unix-socket /run/alp/api/console.sock -s -m 90 -b /run/w-jar -c /run/w-jar -H 'Origin: http://127.0.0.1:8411' -H 'Content-Type: application/json' "\$@"; }
ok() { echo "ok:   \$1"; }
bad() { echo "FAIL: \$1"; }
# Search a raw device for text. -z: NUL ends a "line", so a zeroed disk
# never becomes one huge line (CI run 41638245800: grep was OOM-killed).
# Exit 0 found, 1 not found, 2+ the search itself failed.
has() { grep -a -q -z -F "\$1" "\$2"; }
echo WIPE-BEGIN
c -X POST \$A/password/setup -d '{"password":"","protection":"none"}' >/dev/null
for i in \$(seq 60); do mountpoint -q /var/lib/alp-index && break; sleep 2; done
idx=\$(lsblk -nrpo NAME,PARTTYPE | awk 'toupper(\$2)=="A3E1C6B2-5B7E-4F0A-9C1D-6B2F0E8A4D11"{print \$1}' | head -1)
# Where the gallery database lives (ADR 0011): plain on a level 1 stick.
mkdir -p /var/lib/alp-index/immich
for i in \$(seq 64); do echo "$marker"; done > /var/lib/alp-index/immich/marker.txt
sync
has "$marker" "\$idx" && ok "marker is on the raw partition before reset" || bad "marker not found before reset (\$idx)"
t=\$(c -X POST \$A/reset/confirm -d '{"password":""}' | grep -o '"confirm": *"[0-9a-f]*"' | grep -o '[0-9a-f]\{16,\}')
c -X POST \$A/reset -d "{\\"password\\":\\"\\",\\"confirm\\":\\"\$t\\"}" >/run/w-reset
# Polled every second, the whole state kept: once everything is deleted the
# job stays at step "restarting" for a few seconds, then alpd restarts.
rj= st=
for i in \$(seq 1200); do
  st=\$(c \$A/state | tr -d '\n')
  rj=\$(echo "\$st" | grep -o '"job": *{[^}]*"id": *"reset"[^}]*}' | head -1)
  echo "\$rj" | grep -qE '"state": *"(done|failed)"|"step": *"restarting"' && break
  sleep 1
done
echo "\$rj" | grep -q '"step": *"restarting"' && ok "level 1: reset job deleted everything (restarting)" || bad "level 1: reset job did not finish: \$rj \$(cat /run/w-reset)"
echo "\$st" | grep -q 'overwritten with zeros' && ok "level 1: the result names the method" || bad "level 1: the result does not name the method"
[ ! -e /var/lib/alp/live/index-wipe-pending ] && ok "level 1: no unfinished wipe left" || bad "level 1: wipe marker left"
how=\$(journalctl -b -u alpd --no-pager | grep -o 'wipe: [^ ]*: .*' | tail -1)
echo "\$how"
# Review W4: an edges-only wipe would also hide a marker in the first 16 MiB.
case "\$how" in
  *"secure: "*"overwritten with zeros"*) ok "level 1: the whole partition was overwritten with zeros" ;;
  *) bad "level 1: not a full overwrite: \$how" ;;
esac
r=
for i in \$(seq 60); do c \$A/state | grep -q '"id": *"power.restart"' && { r=1; break; }; sleep 1; done
[ -n "\$r" ] && ok "level 1: the computer restarts by itself" || bad "level 1: no restart after the reset"
echo WIPE-END
# The restart ends this boot (the runner's QEMU has -no-reboot).
sleep 600
GUEST

# Boot 4, after that restart: the marker is nowhere on the raw partition.
read -r -d '' guest4 <<GUEST || true
set -u
A=http://127.0.0.1:8411/api/v1/live
c() { curl --unix-socket /run/alp/api/console.sock -s -m 90 -H 'Origin: http://127.0.0.1:8411' -H 'Content-Type: application/json' "\$@"; }
ok() { echo "ok:   \$1"; }
bad() { echo "FAIL: \$1"; }
has() { grep -a -q -z -F "\$1" "\$2"; }
echo MARK-BEGIN
for i in \$(seq 60); do c \$A/state >/dev/null && break; sleep 2; done
c \$A/state | tr -d '\n' | grep -qE '"lock": *\{[^}]*"state": *"setup"' && ok "level 1: the stick starts at setup after the restart" || bad "level 1: the stick did not start at setup"
idx=\$(lsblk -nrpo NAME,PARTTYPE | awk 'toupper(\$2)=="A3E1C6B2-5B7E-4F0A-9C1D-6B2F0E8A4D11"{print \$1}' | head -1)
has "$marker" "\$idx"; g=\$?
case \$g in
  1) ok "level 1: the marker is gone from the raw partition" ;;
  0) bad "level 1: the marker is still on the raw partition" ;;
  *) bad "level 1: the raw partition could not be searched (grep \$g)" ;;
esac
echo MARK-END
GUEST
b64w=$(base64 -w0 <<<"$guest3")
status=0
export ALP_OVERLAY="$work/stick-level1.qcow2"
# Ends with alpd's restart too: the whole console from a copy (see boot 1).
ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="-/bin/bash -c 'echo $b64w | base64 -d | bash'" ALP_PROBE_DELAY=15 ALP_QEMU_ARGS="$args" ALP_SERIAL_COPY="$work/boot3.log" \
    "$here/run-vm.sh" "$image" 1800 >"$work/boot3.out" 2>&1 || status=$?
out3=$(tr -d '\r' <"$work/boot3.log" 2>/dev/null || true)
res3=$(sed -n '/WIPE-BEGIN/,/WIPE-END/p' <<<"$out3" | grep -E '^(ok|FAIL):|wipe: ' || true)
echo "$res3"
if ! restarted "$status" "$out3" WIPE-END || ! grep -q 'WIPE-END' <<<"$out3"; then
    tail -n 80 "$work/boot3.out"; echo "FAIL: T-LIVE-04 boot 3 did not end in a restart (runner status $status)" >&2; exit 1
fi
b64m=$(base64 -w0 <<<"$guest4")
status=0
out4=$(ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="-/bin/bash -c 'echo $b64m | base64 -d | bash'" ALP_PROBE_DELAY=15 ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 1200 2>&1) || status=$?
res4=$(sed -n '/MARK-BEGIN/,/MARK-END/p' <<<"$out4" | tr -d '\r' | grep -E '^(ok|FAIL):' || true)
echo "$res4"
# Fail closed: every check of boots 3 and 4 must have printed (CI run
# 41622595568 showed only the first two lines and still passed).
need=("the marker is gone from the raw partition" "no unfinished wipe left"
      "the whole partition was overwritten with zeros" "the result names the method"
      "the computer restarts by itself" "the stick starts at setup after the restart")
missing=0
for n in "${need[@]}"; do grep -qF "ok:   level 1: $n" <<<"$res3"$'\n'"$res4" || missing=1; done
if (( status != 0 )) || (( missing )) || ! grep -q 'MARK-END' <<<"$out4"; then
    tail -n 80 <<<"$out4" | tr -d '\r'; echo "FAIL: T-LIVE-04 boot 3/4 (a check did not run)" >&2; exit 1
fi

fail=0
grep -q '^FAIL:' <<<"$res" && fail=1
grep -q '^FAIL:' <<<"$res2" && fail=1
grep -q '^FAIL:' <<<"$res3" && fail=1
grep -q '^FAIL:' <<<"$res4" && fail=1
snapshot() { tr -d '\r' <<<"$out" | grep -m1 "^SNAP-$1 " | cut -d' ' -f2-; }
expect_jq() { # what, snapshot, jq test
    if jq -e "$3" >/dev/null 2>&1 <<<"$(snapshot "$2")"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}
expect_jq "archive.state is none after cancel" CANCELLED '.archive.state == "none"'
expect_jq "archive.state is open after the second create" OPEN '.archive.state == "open"'
expect_jq "archive.state is none after reset" RESET '.archive.state == "none"'
expect_jq "lock.state is setup after reset" RESET '.lock.state == "setup"'
state2=$(tr -d '\r' <<<"$out2" | grep -m1 '^STATE2 ' | cut -d' ' -f2-)
if jq -e '.lock.state == "setup" and .setup.finished == false' >/dev/null 2>&1 <<<"$state2"; then
    echo "ok:   after the restart the stick starts at setup"
else echo "FAIL: after the restart the stick did not start at setup" >&2; fail=1; fi
if [[ $(sha256sum "$internal" | cut -d' ' -f1) == "$before" ]]; then echo "ok:   computer's disk unchanged (byte for byte)"
else echo "FAIL: computer's disk changed" >&2; fail=1; fi
(( fail == 0 )) || { echo "FAIL: T-LIVE-04" >&2; exit 1; }
echo "PASS: T-LIVE-04"
