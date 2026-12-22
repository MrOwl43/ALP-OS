# shellcheck shell=bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Fixed settings of the Terminal's shell (docs/plans/live-terminal.md).
#
# Nothing typed here is logged or kept (T4, ADR 0062): any part of a line can
# be a password, also its first word. The protection is elsewhere: the
# unprivileged user, the firewall rule (T1) and the unit's sandbox (T3).

# No history file, here and in a shell started from here.
export HISTFILE=
HISTSIZE=1000
HISTCONTROL=
# Rule 5: no input for 10 minutes at the prompt ends the session (ttyd
# --once then ends the unit).
readonly TMOUT=600

# T6: the system log as it was when the session started, written by root
# from fixed sources (alpctl live term-logs); nothing typed here reaches
# journalctl with privileges.
logs() { more /run/alp-terminal/logs.txt; }

PS1='alp-term \w \$ '
cd /tmp || true
echo "What you type here is not kept in any log."
echo "Type 'logs' to read the system log (as it was when this session started)."
