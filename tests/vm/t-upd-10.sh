#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Guest commands are single-quoted on purpose: they expand in the VM.
# shellcheck disable=SC2016
# T-UPD-10: a new version on an installed computer (T-UPD-02 does the same on
# the Live stick). CI only, on a sparse 40 GiB file of its own.
#   1. setup v3 on the installer stick installs <image> on ALPTARGET01;
#   2. the installed disk starts, a test file is put in the archive, and
#      alpd's update API finds, checks and writes <next-version>, offered by
#      a local web server and signed with a key made for this test;
#   3. the disk starts the new version by itself, the start is marked good,
#      and the archive opens with the test file intact.
#
# Usage: tests/vm/t-upd-10.sh <image> <next-image> <next-version>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
# shellcheck disable=SC1091
. "$here/../lib/qa.sh"
image=${1:?usage: t-upd-10.sh <image> <next-image> <next-version>}
next=${2:?usage: t-upd-10.sh <image> <next-image> <next-version>}
version=${3:?usage: t-upd-10.sh <image> <next-image> <next-version>}
for f in "$image" "$next"; do [[ -f $f ]] || { echo "FAIL: image not found: $f" >&2; exit 2; }; done

work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-upd-10.XXXXXX)
srv_pid=
trap '[[ -z $srv_pid ]] || kill "$srv_pid" 2>/dev/null; rm -rf "$work"' EXIT
origin=http://127.0.0.1:8411
pw=alpha-test-password-4
port=$(qa_free_port)
fail() { echo "FAIL: T-UPD-10: $*" >&2; exit 1; }
between() { sed -n "/$1-BEGIN/,/$1-END/p" <<<"$out" | tr -d '\r'; }
running() { grep -o 'IMAGE_VERSION="\?[0-9.]*' <<<"$out" | head -n 1 | tr -d '"' | cut -d= -f2; }

# Part 1: install.
target="$work/target.raw"
truncate -s 40G "$target"
status=0
out=$(ALP_RAM=${ALP_RAM:-2G} ALP_PROBE_DELAY=10 \
    ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <"$here/../lib/setup-v3.sh") | base64 -d > /run/setup3.sh; bash /run/setup3.sh console $pw ALPTARGET01\"" \
    ALP_QEMU_ARGS="-drive if=none,id=tgt,format=raw,file=$target -device virtio-blk-pci,drive=tgt,serial=ALPTARGET01" \
    "$here/run-vm.sh" "$image" 1200) || status=$?
if (( status != 0 )) || ! grep -q '^SETUP3-PLACE-AFTER "place":"installed"' <<<"$out"; then
    tail -n 60 <<<"$out" | cut -c1-300; fail "the install did not finish"
fi
echo "ok:   installed on a disk"

# The update files of the next version, signed with a key that exists only here.
mkdir -m 700 "$work/gnupg"
mkdir "$work/srv"
"$here/../../tools/update-files.sh" "$next" "$version" "$work/srv" >/dev/null
export GNUPGHOME="$work/gnupg"
gpg --batch --quiet --passphrase '' --quick-generate-key 'T-UPD-10 test key' ed25519 sign never
gpg --batch --yes --detach-sign -o "$work/srv/SHA256SUMS.gpg" "$work/srv/SHA256SUMS"
pubring=$(gpg --export | base64 -w0)
gpgconf --kill all 2>/dev/null || true
unset GNUPGHOME
(cd "$work/srv" && exec python3 -I -m http.server "$port" --bind 127.0.0.1 >/dev/null 2>&1) &
srv_pid=$!

# In the guest: this test's key and web server instead of the project's.
testsrc="-/bin/bash -c 'mkdir -p /run/alp-test/d && for f in /usr/lib/sysupdate.d/*.transfer; do sed \"s|^Path=https://.*|Path=http://10.0.2.2:$port/|\" \$f > /run/alp-test/d/\$(basename \$f); done && mount --bind /run/alp-test/d /usr/lib/sysupdate.d && echo $pubring | base64 -d > /run/alp-test/pubring.gpg && mount --bind /run/alp-test/pubring.gpg /usr/lib/systemd/import-pubring.gpg && echo TESTSRC-ok'"
wait_open='-/bin/bash -c "for i in $(seq 150); do mountpoint -q /var/lib/alp-pool/files && break; sleep 2; done; mountpoint -q /var/lib/alp-pool/files && echo POOL-OPEN=yes || echo POOL-OPEN=no"'
os_version="-/bin/bash -c 'echo \$(grep ^IMAGE_VERSION= /usr/lib/os-release || echo IMAGE_VERSION=none)'"
sum='-/bin/bash -c "sha256sum /var/lib/alp-pool/files/t.bin | sed s/^/SUM=/"'
api_script=$(base64 -w0 <<'SCRIPT'
api() { curl --unix-socket /run/alp/api/console.sock -s -m 20 -H "Origin: http://127.0.0.1:8411" -H "Cookie: $(cat /run/qa-cookie)" "$@"; }
post() { api -X POST -H "Content-Type: application/json" -d "{}" "http://127.0.0.1:8411/api/v1/live/update/$1" | head -c 300; echo; }
newer() { api http://127.0.0.1:8411/api/v1/live/state | grep -o '"newer":{[^}]*}' | head -n 1; }
wait_for() { # state word, tries of 2 s
    for _ in $(seq "$2"); do
        n=$(newer); case $n in *"\"state\":\"$1\""*) break ;; esac; sleep 2
    done
    echo "API-$1 $n"
}
echo "API-POST-check $(post check)"; wait_for available 60
echo "API-POST-apply $(post apply)"; wait_for installed 600
SCRIPT
)
check() { printf '%s' "-/bin/bash -c 'echo $1-BEGIN; alpctl live update check 2>&1 | tail -n 8; echo $1-END'"; }
boot() { # probe, seconds: start the installed disk; its overlay and TPM are kept
    local status=0
    out=$(ALP_DISK_SERIAL=ALPTARGET01 ALP_OVERLAY="$work/installed.qcow2" ALP_OVERLAY_SIZE=40G ALP_TPM=1 ALP_TPM_STATE="$work/tpm" \
        ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$1" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="-nic user,model=virtio-net-pci" \
        "$here/run-vm.sh" "$target" "$2") || status=$?
    (( status == 0 )) || { tail -n 60 <<<"$out" | cut -c1-300; fail "the installed disk did not come up"; }
}

# Part 2: the installed computer updates.
boot "$wait_open
$os_version
-/bin/bash -c \"head -c 20M /dev/urandom > /var/lib/alp-pool/files/t.bin && sync\"
$sum
$(QA_HTTP_TIMEOUT=90 qa_http_probe SIGNIN POST /api/v1/live/console/signin "$origin" "{\"password\":\"$pw\"}")
$testsrc
-/bin/bash -c 'echo APPLY-BEGIN; echo $api_script | base64 -d > /run/alp-test/api.sh; bash /run/alp-test/api.sh 2>&1; echo APPLY-END'
$(check CHECK1)" 1800
grep -q '^POOL-OPEN=yes' <<<"$out" || fail "the archive did not open before the update"
grep -q '^TESTSRC-ok' <<<"$out" || fail "the test's update source could not be put in place"
old=$(running)
[[ -n $old && $old != "$version" ]] || fail "the installed version is '$old'"
before=$(sed -n 's/^SUM=\([0-9a-f]\{64\}\).*/\1/p' <<<"$out" | head -n 1)
[[ -n $before ]] || fail "the test file was not written"
between APPLY | grep -q '^API-installed .*"state":"installed"' || fail "alpd did not write the update: $(between APPLY) $(between CHECK1)"
between CHECK1 | grep -q "^start-file alp-os_$version+3-0.efi" || fail "the new start file has no boot counter of three tries: $(between CHECK1)"
echo "ok:   $old finds, checks and writes $version"

# Part 3: the new version starts, is marked good, and the archive is intact.
boot "$wait_open
-/bin/bash -c 'for i in \$(seq 90); do systemctl is-active -q systemd-bless-boot.service && break; sleep 2; done; echo BLESS-\$(systemctl is-active systemd-bless-boot.service)'
$os_version
$sum
$(check CHECK2)" 900
[[ $(running) == "$version" ]] || fail "after the restart it runs '$(running)', not $version"
grep -q '^BLESS-active' <<<"$out" || fail "the healthy start was not marked good"
between CHECK2 | grep -q "^start-file alp-os_$version.efi" || fail "the start file still has its boot counter: $(between CHECK2)"
grep -q '^POOL-OPEN=yes' <<<"$out" || fail "the archive did not open after the update"
grep -q "^SUM=$before" <<<"$out" || fail "the test file changed or is gone after the update"
echo "ok:   $version starts by itself, is marked good, and the archive is intact"
echo "PASS: T-UPD-10"
