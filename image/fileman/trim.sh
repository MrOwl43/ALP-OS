#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Takes out of the image what "nautilus" brings along and the file manager
# does not use (drop.list, ADR 0085), and stops the build when the file
# manager would then miss something, or when a service that hands out root's
# rights would stay. mkosi runs it after the packages are installed;
# tests/ci/t-fileman-01.sh runs it in the test's own Debian (no BUILDROOT).
set -euo pipefail
# mkosi runs a copy of this script alone, away from its folder.
here=${SRCDIR:+$SRCDIR/fileman}
list=${here:-$(dirname "$(realpath "$0")")}/drop.list
root=${BUILDROOT:-}
run=()
[[ -z $root ]] || run=(mkosi-chroot)
fail() { echo "FAIL: file manager: $*" >&2; exit 1; }

[[ -s $list ]] || fail "$list is not there"
mapfile -t want < <(grep -vE '^(#|$)' "$list")
# With no names dpkg would speak of every package there is.
((${#want[@]})) || fail "$list names no package"
# shellcheck disable=SC2016 # dpkg-query fills these in
mapfile -t gone < <("${run[@]}" dpkg-query -W -f '${db:Status-Status} ${Package}\n' "${want[@]}" 2>/dev/null | sed -n 's/^installed //p')
((${#gone[@]})) || fail "nothing of drop.list is installed: is nautilus there?"
# Only the file manager's own packages may miss one of them: anything else
# would be a part of ALP-OS that needs it.
needs=$("${run[@]}" dpkg --simulate --force-depends --purge "${gone[@]}" 2>&1 | sed -n 's/^ \([^ :]*\)[^ ]* depends on .*/\1/p' | sort -u | grep -vxE 'nautilus|libgnome-autoar-0-0|libgnome-desktop-4-2t64|libgexiv2-2|libexiv2-28|libtinysparql-3.0-0|libjson-glib-1.0-0|libportal[a-z0-9-]*' | grep -vxF -f <(printf '%s\n' "${gone[@]}") || true)
[[ -z $needs ]] || fail "these packages need something of drop.list: $needs"
# The file manager reads the indexer's settings at its start and ends without
# them, so their description stays, and only that.
keep=$(mktemp -d)
trap 'rm -rf "$keep"' EXIT
schemas=usr/share/glib-2.0/schemas
cp "$root/$schemas"/org.freedesktop.Tracker3.* "$keep/" || fail "the indexer's settings are not where they were"
out=$("${run[@]}" dpkg --purge --force-depends "${gone[@]}" 2>&1) || { tail -n 20 <<<"$out" >&2; fail "the packages do not go"; }
cp "$keep"/* "$root/$schemas/"
"${run[@]}" /usr/lib/x86_64-linux-gnu/glib-2.0/glib-compile-schemas --strict "/$schemas" || fail "its settings do not compile"
grep -qs org.freedesktop.Tracker3.Miner.Files "$root/$schemas/gschemas.compiled" || fail "the indexer's settings are missing"

[[ -x $root/usr/bin/nautilus ]] || fail "nautilus is missing"
[[ -x $root/usr/bin/dbus-run-session ]] || fail "dbus-run-session is missing"
missing=$("${run[@]}" ldd /usr/bin/nautilus | grep 'not found' || true)
[[ -z $missing ]] || fail "nautilus misses $missing"
[[ -s $root/usr/share/glib-2.0/schemas/gschemas.compiled ]] || fail "its settings are not compiled"
grep -qs org.gnome.nautilus.preferences "$root/usr/share/glib-2.0/schemas/gschemas.compiled" || fail "its settings are missing"
[[ -s $root/usr/share/mime/mime.cache ]] || fail "the kinds of files are missing (shared-mime-info)"
for f in usr/lib/polkit-1 usr/libexec/udisks2 usr/share/dbus-1/system-services/org.freedesktop.UDisks2.service \
    usr/share/dbus-1/system-services/org.freedesktop.PolicyKit1.service usr/libexec/gvfsd usr/lib/gvfs/gvfsd; do
    [[ ! -e $root/$f ]] || fail "$f must not be in the image"
done
# Nothing of it starts by itself, in no user's session.
rm -f "$root"/usr/share/dbus-1/services/org.{gnome.Nautilus,freedesktop.FileManager1}.service \
    "$root"/usr/share/applications/{org.gnome.Nautilus,nautilus-autorun-software}.desktop \
    "$root"/usr/bin/nautilus-autorun-software
