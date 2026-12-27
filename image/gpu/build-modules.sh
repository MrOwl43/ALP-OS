#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Builds NVIDIA's open kernel modules (driver.lock, ADR 0060; MIT and
# GPL-2.0) for exactly the kernel in the image: in the container of
# tools/build-screen.sh, with the headers of the image's own snapshot. They
# go into the read-only system, so a computer never builds or loads a
# module that is not part of ALP-OS.
#
# Usage: image/gpu/build-modules.sh <new-dir>   (a folder that is not there)
# Writes <new-dir>/usr/lib/modules/<kernel>/updates/nvidia/*.ko.xz, the
# licence text and <new-dir>/usr/lib/alp/gpu/nvidia-modules (the version).
# Needs docker or podman. Takes a cargo slot (tests/lib/locks.sh).
set -euo pipefail
cd "$(dirname "$0")/../.."
out=${1:?usage: build-modules.sh <new-dir>}
[[ ! -e $out ]] || { echo "build-modules: $out is there already; give a new folder" >&2; exit 1; }

IMAGE=$(sed -n 's/^IMAGE="\(.*\)"/\1/p' tools/build-screen.sh)
SNAPSHOT=$(sed -n 's/^Snapshot=//p' image/mkosi.conf)
EPOCH=$(sed -n 's/^SourceDateEpoch=//p' image/mkosi.conf)
read -r _ VERSION COMMIT URL < <(grep '^modules ' image/gpu/driver.lock)
[[ -n $IMAGE && -n $SNAPSHOT && -n $EPOCH && -n $COMMIT ]] || { echo "build-modules: a pinned value is missing" >&2; exit 1; }

engine=$(command -v podman || command -v docker || true)
[[ -n $engine ]] || { echo "build-modules: needs podman or docker" >&2; exit 1; }
# Beside it first: a build that fails leaves nothing under the final name,
# which would stop the next try.
mkdir -p "$(dirname "$out")"
new=$(mktemp -d "$out.XXXXXX.new")
trap 'rm -rf "$new"' EXIT
chmod 0755 "$new"
# One compiler per 2 GB of memory at most (MAKE_JOBS: another number).
gb=$(awk '/^MemAvailable/ { print int($2 / 2097152) }' /proc/meminfo)
jobs=$(nproc)
[[ $gb -ge $jobs ]] || jobs=$((gb > 0 ? gb : 1))
jobs=${MAKE_JOBS:-$jobs}

# shellcheck disable=SC2016  # the script runs inside the container
tests/lib/locks.sh cargo "$engine" run --rm -v "$(realpath "$new"):/out" -e JOBS="$jobs" \
    -e SNAPSHOT="$SNAPSHOT" -e EPOCH="$EPOCH" -e VERSION="$VERSION" -e COMMIT="$COMMIT" -e URL="$URL" \
    "$IMAGE" bash -euo pipefail -c '
        # The kernel comes from the security archive when that is newer, as
        # in the image (mkosi uses both; VERIFY in the first build).
        : >/etc/apt/sources.list.d/debian.sources
        echo "deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/$SNAPSHOT/ trixie main
deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/$SNAPSHOT/ trixie-updates main
deb [check-valid-until=no] http://snapshot.debian.org/archive/debian-security/$SNAPSHOT/ trixie-security main" >/etc/apt/sources.list
        printf "Package: *\nPin: origin snapshot.debian.org\nPin-Priority: 1001\n" >/etc/apt/preferences.d/snapshot
        apt-get update -q
        apt-get -y -q --allow-downgrades dist-upgrade
        apt-get install -y -q --no-install-recommends ca-certificates git make gcc g++ libc6-dev xz-utils kmod linux-headers-amd64
        kernel=$(basename /lib/modules/*-amd64)
        [ -e "/lib/modules/$kernel/build" ] || { echo "no headers for one kernel: $kernel" >&2; exit 1; }

        # A commit names its whole content (git checks it).
        git init -q /src && cd /src
        git fetch -q --depth 1 "$URL" "$COMMIT"
        git checkout -q FETCH_HEAD
        [ "$(git rev-parse HEAD)" = "$COMMIT" ]
        grep -q "^NVIDIA_VERSION = $VERSION\$" version.mk

        # The same input gives the same files (just repro-check).
        export SOURCE_DATE_EPOCH="$EPOCH" KBUILD_BUILD_TIMESTAMP="@$EPOCH" KBUILD_BUILD_USER=alp-os KBUILD_BUILD_HOST=alp-os
        export NV_BUILD_USER=alp-os NV_BUILD_HOST=alp-os
        make -j"$JOBS" modules KERNEL_UNAME="$kernel" DATE="date -u -d @$EPOCH"

        to=/out/usr/lib/modules/$kernel/updates/nvidia
        mkdir -p "$to" /out/usr/lib/alp/gpu
        for m in nvidia nvidia-modeset nvidia-drm; do
            strip --strip-debug "kernel-open/$m.ko"
            [ "$(modinfo -F version "kernel-open/$m.ko")" = "$VERSION" ]
            [ "$(modinfo -F vermagic "kernel-open/$m.ko" | cut -d" " -f1)" = "$kernel" ]
            xz --check=crc32 --lzma2=dict=1MiB -c "kernel-open/$m.ko" >"$to/$m.ko.xz"
        done
        install -m 0644 COPYING /out/usr/lib/alp/gpu/nvidia-modules.COPYING
        echo "$VERSION" >/out/usr/lib/alp/gpu/nvidia-modules
        chown -R "$(stat -c %u:%g /out)" /out
    '
mv -T --no-clobber "$new" "$out"
[[ ! -e $new ]] || { echo "build-modules: $out appeared meanwhile" >&2; exit 1; }
echo "build-modules: NVIDIA $VERSION in $out"
