#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Disks for the local drive-erase check (docs/streams/local-vm.md, "Drive erasing").
Works only on image files in a run-local.py state folder; needs Docker and qemu-img.

  make <state>                write data1 (Windows-like), data2 (old ALP-Archive),
                              data3 (bystander) and keep a copy of data3
  scan <state>                count each disk's marker in what a guest can read
  keep <state>                is data3 still what `make` wrote?
  plant <state> <n> <offset>  write 1 MiB of a marker at byte <offset> of data<n>
Run `scan` and `keep` only with the VM stopped.
"""
import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path

MARK = {1: b'ALPMARK-WINDOWS-7f3a', 2: b'ALPMARK-ARCHIVE-9c1e', 3: b'ALPMARK-KEEP-4b8d'}
PLANT = b'ALPMARK-END-2d6f'
TOOLS = 'alp-erase-disks:bookworm'
DOCKERFILE = '''FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \\
    btrfs-progs dosfstools e2fsprogs fdisk ntfs-3g qemu-utils
'''
# Runs inside the container; /out is the state folder.
MAKE = r'''set -eu
cd /tmp
fill() { yes "$2" | head -c "$3" > "$1"; }
part() { dd if="$1" of=disk.raw bs=1M seek="$2" conv=sparse,notrunc status=none; }
done_() { qemu-img convert -O qcow2 disk.raw "/out/data$1.qcow2"; rm -f disk.raw p*.img; }

# 1: Windows-like: ESP, Microsoft reserved, NTFS
truncate -s 80G disk.raw
printf '%s\n' 'label: gpt' 'start=1MiB,size=100MiB,type=U' \
  'size=16MiB,type=E3C9E316-0B5C-4DB8-817D-F92DF00215AE' \
  'type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7' | sfdisk -q disk.raw
truncate -s 100M p1.img; mkfs.vfat -F 32 p1.img >/dev/null; part p1.img 1
truncate -s 81000M p3.img; mkntfs -F -Q -q -L Windows p3.img
fill photo "@WIN@" 200M; ntfscp p3.img photo family-photos.bin; part p3.img 117
done_ 1

# 2: an old ALP-OS archive without encryption: alp-data, Btrfs "alp-pool"
truncate -s 80G disk.raw
printf '%s\n' 'label: gpt' 'start=1MiB,name=alp-data' | sfdisk -q disk.raw
mkdir files; fill files/photo "@ARC@" 200M
truncate -s 81000M p1.img; mkfs.btrfs -q -L alp-pool --rootdir files p1.img; part p1.img 1
rm -r files
done_ 2

# 3: a disk nobody chooses
truncate -s 72G disk.raw
printf '%s\n' 'label: gpt' 'start=1MiB' | sfdisk -q disk.raw
mkdir files; fill files/photo "@KEEP@" 100M
truncate -s 73000M p1.img; mkfs.ext4 -q -F -L Keep -d files p1.img; part p1.img 1
done_ 3
'''


def run(*cmd, **kw):
    kw.setdefault('timeout', 900)
    return subprocess.run(cmd, check=True, **kw)


def make(state):
    state.mkdir(parents=True, exist_ok=True)
    have = subprocess.run(['docker', 'image', 'inspect', TOOLS], capture_output=True, timeout=60)
    if have.returncode:
        run('docker', 'build', '--platform', 'linux/arm64', '-t', TOOLS, '-', input=DOCKERFILE.encode())
    script = MAKE
    for name, n in (('WIN', 1), ('ARC', 2), ('KEEP', 3)):
        script = script.replace(f'@{name}@', MARK[n].decode())
    run('docker', 'run', '--rm', '--network', 'none', '-v', f'{state}:/out', TOOLS, 'sh', '-c', script)
    shutil.copyfile(state / 'data3.qcow2', state / 'data3.before.qcow2')
    print('data3 sha256', sha256(state / 'data3.qcow2'))


def sha256(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        while block := f.read(1 << 22):
            h.update(block)
    return h.hexdigest()


def count(disk, mark):
    """Occurrences of mark in the guest-visible data of a qcow2 disk without a backing file."""
    ranges = json.loads(run('qemu-img', 'map', '--output=json', str(disk), capture_output=True).stdout)
    found, tail, end = 0, b'', None
    with open(disk, 'rb') as f:
        for r in ranges:
            if not r['data'] or r['zero']:
                continue
            if r['start'] != end:
                tail = b''
            f.seek(r['offset'])
            left = r['length']
            while left:
                block = f.read(min(left, 1 << 22))
                if not block:
                    sys.exit(f'FAIL: {disk} ends early')
                left -= len(block)
                buf = tail + block
                found += buf.count(mark)
                tail = buf[-(len(mark) - 1):]
            end = r['start'] + r['length']
    return found


def main(argv):
    if len(argv) < 2 or argv[0] not in ('make', 'scan', 'keep', 'plant'):
        sys.exit(__doc__)
    cmd, state = argv[0], Path(argv[1]).resolve()
    if cmd == 'make':
        make(state)
    elif cmd == 'scan':
        for n, mark in MARK.items():
            disk = state / f'data{n}.qcow2'
            print(f'data{n}: {mark.decode()} x{count(disk, mark)}, end mark x{count(disk, PLANT)}')
    elif cmd == 'keep':
        now, before = state / 'data3.qcow2', state / 'data3.before.qcow2'
        print('sha256 before', sha256(before), '\nsha256 after ', sha256(now))
        run('qemu-img', 'compare', str(before), str(now))
    else:
        n, offset = int(argv[2]), int(argv[3])
        pattern = state / 'plant.bin'
        pattern.write_bytes(PLANT * ((1 << 20) // len(PLANT)))
        run('qemu-io', '-f', 'qcow2', '-c', f'write -s {pattern} {offset} {pattern.stat().st_size}',
            str(state / f'data{n}.qcow2'))


if __name__ == '__main__':
    main(sys.argv[1:])
