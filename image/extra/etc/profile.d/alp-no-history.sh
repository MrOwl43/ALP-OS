# shellcheck shell=sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# No history file in any login shell: a typed command can hold a password
# (ADR 0062). The terminals set the same in their own files.
export HISTFILE=
