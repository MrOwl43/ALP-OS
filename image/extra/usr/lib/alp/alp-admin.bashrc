# shellcheck shell=bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Fixed settings of the maintenance terminal (ADR 0043, ADR 0047), started
# by alpd as `admin` in a window on the screen after the ALP-OS Password.
#
# Nothing typed here is logged or kept (ADR 0062): any part of a line can be
# a password, also its first word. alpd records that the terminal was opened
# and closed; the unit keeps what sudo and PAM say out of the journal, which
# would store the whole command line with it.

# No history file, here and in a shell started from here.
export HISTFILE=
HISTSIZE=1000
HISTCONTROL=ignorespace
# alpd ends the session after the console's "Lock after" time without
# typing; this is the last stop when alpd cannot.
readonly TMOUT=1800

PS1='alp-admin \w \$ '
echo "ALP-OS maintenance terminal."
echo "What you type here is not kept in any log."
echo "For administrator rights: sudo <command> (asks your ALP-OS Password)."
echo "Hide this window with its Hide button; Ctrl+Alt+Shift+T brings it back."
echo "Type 'exit' to end. It also ends when the screen locks, after the"
echo "screen's lock time without typing, and after one hour, even while a"
echo "command still runs: do not start long repairs or copies here."
