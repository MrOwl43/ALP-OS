#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# What the full file manager (Settings > Advanced) brings into the image, from
# the snapshot the image is built from.
set -e
sn=$(sed -n 's/^Snapshot=//p' /s/image/mkosi.conf)
rm -f /etc/apt/sources.list.d/*; echo "deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/$sn trixie main non-free-firmware contrib" >/etc/apt/sources.list
printf 'Acquire::Retries "5";\n' >/etc/apt/apt.conf.d/9
apt-get update -q 2>&1 | tail -2
pk() { python3 - "$@" <<'P'
import sys,configparser,re
out=[]
for f in sys.argv[1:]:
    on=False
    for l in open(f):
        l=l.split('#')[0].rstrip()
        if re.match(r'[A-Za-z]+=',l): on=l.startswith('Packages='); l=l.split('=',1)[1] if on else ''
        elif not l.startswith((' ','\t')): on=on and l=='' 
        if on: out+=l.split()
print(' '.join(out))
P
}
apt-get install -y -q python3 >/dev/null 2>&1
B=$(pk /s/image/mkosi.conf $(ls /s/image/mkosi.conf.d/*.conf /s/image/mkosi.conf.d/*/mkosi.conf 2>/dev/null) /s/image/mkosi.profiles/installed/mkosi.conf)
echo "BASE $B"
apt-get install -s --no-install-recommends $B 2>&1 | sed -n 's/^Inst \([^ ]*\).*/\1/p' | sort >/tmp/a; wc -l </tmp/a
apt-get install -s --no-install-recommends $B nautilus 2>&1 | sed -n 's/^Inst \([^ ]*\).*/\1/p' | sort >/tmp/b
echo "NEW:"; for p in $(comm -13 /tmp/a /tmp/b); do apt-cache show $p | awk -v p=$p '/^Version/{v=$2}/^Installed-Size/{s=$2}/^Depends/{d=$0}END{print "N",p,v,s,d}'; done
for p in nautilus gvfs gvfs-daemons udisks2 cage wtype grim dbus-bin; do apt-cache show $p | grep -E "^(Package|Version|Depends|Recommends)"; done
apt-get install -y -q --no-install-recommends nautilus >/tmp/i 2>&1 || tail /tmp/i
for p in nautilus nautilus-data gvfs gvfs-daemons gvfs-libs udisks2 polkitd localsearch tinysparql xdg-desktop-portal-gtk; do echo "== $p"; dpkg -L $p 2>/dev/null | grep -vE "/locale|/doc|/man/|/help/" | tr '\n' ' '; done
