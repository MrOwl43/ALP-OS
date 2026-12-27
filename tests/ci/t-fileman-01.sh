#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-FILEMAN-01 (ADR 0085): the full file manager, every action from end to end.
# The image's own packages (Debian trixie at the image's snapshot, trimmed by
# image/fileman/trim.sh), systemd, cage without a display, the real alpd, the
# real unit and GNOME's Files, driven by keys, on real file systems in files.
# Only the list of disks (/sys/block) is made up. In a container; no virtual
# computer.
#
# Checks (t-fileman-01.py): what it shows and what it never shows; look-only is
# look-only; copy, change, delete and rename on the one disk that is allowed;
# a disk pulled out while open; the lock while open; closing its window; that
# doing nothing is not taken for use; nothing stays mounted.
#
# Needs docker, root for loop devices, alpd built for musl (ALP_BIN).
set -euo pipefail
root=$(realpath "$(dirname "$(realpath "$0")")/../..")
bin=$(realpath "${ALP_BIN:-$root/target/x86_64-unknown-linux-musl/release}")
out=$root/out/fileman
[[ -x $bin/alpd ]] || { echo "FAIL: no alpd in $bin" >&2; exit 1; }
w=$(mktemp -d)
trap 'sudo docker rm -f alp-fileman >/dev/null 2>&1; sudo rm -rf "$w"' EXIT
mkdir -p "$out" "$w/usr/bin"
cp -r "$root/image/fileman" "$w/fileman"
cp -r "$root/image/mkosi.profiles/installed/extra/usr/lib" "$w/extra-lib"
cp "$bin/alpd" "$w/usr/bin/"
cp "$root/tests/ci/t-fileman-01.py" "$root/tests/ci/t-secret-01.py" "$root/image/units/alpd.service" "$w/"
cp -r "$root/image/dialogs" "$w/"
snapshot=$(sed -n 's/^Snapshot=//p' "$root/image/mkosi.conf")
cat >"$w/Dockerfile" <<D
FROM debian:trixie AS base
RUN rm -f /etc/apt/sources.list.d/* && echo "deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/$snapshot trixie main" >/etc/apt/sources.list
RUN echo 'Acquire::Retries "8";' >/etc/apt/apt.conf.d/9retry && printf 'Package: *\nPin: origin snapshot.debian.org\nPin-Priority: 1001\n' >/etc/apt/preferences.d/snapshot && apt-get update -q && apt-get -y -q --allow-downgrades dist-upgrade
FROM base AS dialogs
RUN apt-get install -y -q --no-install-recommends --allow-downgrades gcc libc6-dev pkg-config libwlroots-0.18-dev libwayland-bin wayland-protocols
COPY dialogs /dialogs
COPY fileman/alp-files-end.c /
RUN /dialogs/build.sh / && gcc -std=gnu17 -O2 -Wall -Wextra -Werror -shared -fPIC -s -Wl,-z,relro,-z,now -o /libalp-files-end.so /alp-files-end.c
FROM base
RUN DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends --allow-downgrades \
    systemd systemd-sysv dbus nautilus cage wtype grim fonts-noto-core adwaita-icon-theme librsvg2-common \
    openssl python3 cryptsetup-bin btrfs-progs dosfstools exfatprogs ntfs-3g e2fsprogs procps \
    gocryptfs fuse3
# As mkosi runs it: a copy of the script alone, the folder by SRCDIR.
COPY fileman /src/fileman
RUN mkdir /work && cp /src/fileman/trim.sh /work/postinst && SRCDIR=/src /work/postinst
COPY usr/bin/alpd /usr/bin/alpd
COPY extra-lib/alp/alp-files /usr/lib/alp/alp-files
COPY extra-lib/sysusers.d/alp-files.conf /usr/lib/sysusers.d/
COPY extra-lib/systemd/system/alp-files.service /usr/lib/systemd/system/
RUN systemd-sysusers && groupadd -g 58411 alp-kiosk && useradd -u 58411 -g 58411 -d /run/alp-kiosk alp-kiosk && systemctl mask systemd-udevd.service systemd-udev-trigger.service systemd-logind.service console-getty.service getty@tty1.service
COPY --from=dialogs /libalp-dialogs.so /libalp-files-end.so /usr/lib/alp/
COPY t-fileman-01.py /t.py
COPY t-secret-01.py /s.py
COPY alpd.service /usr/lib/systemd/system/
CMD ["/sbin/init"]
D
sudo docker build -q -t alp-fileman "$w" || sudo docker build -t alp-fileman "$w"
for m in vfat exfat ntfs3 ext4 btrfs fuse loop; do sudo modprobe "$m" || true; done
grep -qw exfat /proc/filesystems || { echo "FAIL: the test computer has no exFAT" >&2; exit 1; }
sudo docker run -d --name alp-fileman --privileged --cgroupns=private --tmpfs /run --tmpfs /tmp:exec -v "$out:/out" alp-fileman >/dev/null
for _ in $(seq 60); do
    sudo docker exec alp-fileman systemctl is-system-running 2>/dev/null | grep -qE 'running|degraded' && break
    sleep 1
done
rc=0
sudo docker exec alp-fileman python3 -I /t.py || rc=$?
# T-SECRET-01: the Secret folder in the same container.
# The rule of the build server's own system for fusermount3 knows only the usual
# places for a mount. The image has no AppArmor rules, so it is not judged here.
if [ -e /etc/apparmor.d/fusermount3 ]; then
    sudo apparmor_parser -R /etc/apparmor.d/fusermount3
fi
sudo docker exec alp-fileman python3 -I /s.py || rc=$?
# The pictures in the log too, for who cannot fetch the artifact.
if [[ ${PICTURES:-} ]]; then
    for p in "$out"/*.png; do base64 -w 3000 "$p" | sed "s|^|PIC $(basename "$p") |"; done
fi
exit $rc
