#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Builds libalp-dialogs.so into $1 against the image's own wlroots
# (tools/build-screen.sh and tests/ci/t-fileman-01.sh). Needs gcc, pkg-config,
# libwlroots-0.18-dev, libwayland-bin and wayland-protocols.
set -eu
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
wayland-scanner server-header "$(pkg-config --variable=pkgdatadir wayland-protocols)/stable/xdg-shell/xdg-shell.xml" "$t/xdg-shell-protocol.h"
# shellcheck disable=SC2046 # one word per folder is meant
cc -std=gnu17 -O2 -Wall -Wextra -Werror -shared -fPIC -s -Wl,-z,relro,-z,now \
    -isystem "$t" $(pkg-config --cflags-only-I wlroots-0.18 | sed 's/-I/-isystem /g') \
    -o "$1/libalp-dialogs.so" "$(dirname "$0")/alp-dialogs.c"
