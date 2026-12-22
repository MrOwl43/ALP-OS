#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Cuts the power, or stops the program, in the middle of work with the Secret
# folder, and compares every file afterwards (docs/security/secret-folder-check.md).
#
#   sudo tests/live/secret-lab/run.sh /path/to/a/work/folder base
#   sudo tests/live/secret-lab/run.sh /path/to/a/work/folder bases
#   sudo tests/live/secret-lab/run.sh /path/to/a/work/folder move 20
#
# then also: imports, exports, passwords, deletes, makes, fulls, pulls (LAB_FS=ext4), twice, leaks.
# Needs root, gocryptfs, FUSE, loop devices, mkfs.btrfs and mkfs.ext4, and about 3 GB of room.
# Everything is mounted in namespaces of its own: nothing of this computer's is touched.
# Before: cargo build --release -p alp-live --example secret_lab
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
top=$(cd "$here/../../.." && pwd)
export LAB=$1
shift
export LAB_FS=${LAB_FS:-btrfs}
export LAB_BIN=${LAB_BIN:-${CARGO_TARGET_DIR:-$top/target}/release/examples/secret_lab}
export LAB_PATH=$here/shim${LAB_PATH:+:$LAB_PATH}
mkdir -p "$LAB/o" /var/lib/alp-pool/files /var/lib/alp-index
if ! [ -e "$LAB/outer.img" ]; then
    truncate -s 40G "$LAB/outer.img"
    mkfs.btrfs -q "$LAB/outer.img"
fi
mountpoint -q "$LAB/o" || mount -o loop "$LAB/outer.img" "$LAB/o"
exec unshare -mnp --fork --mount-proc --propagation private bash -c '
    umount -l /run/alp/secret /var/lib/alp-index /var/lib/alp-pool/files 2>/dev/null
    mkdir -p /run/alp && mount -t tmpfs lab /run/alp
    python3 -I -c "import fcntl, socket, struct
fcntl.ioctl(socket.socket(), 0x8914, struct.pack(\"16sh\", b\"lo\", 1))"
    cd "$1" && shift && exec python3 lab.py "$@"' lab "$here" "$@"
