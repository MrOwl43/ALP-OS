# shellcheck shell=bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Fixed settings of the maintenance terminal (ADR 0043, ADR 0047), started
# by alpd as `admin` in a window on the screen after the ALP-OS Password.
#
# The command log is a record kept in good faith, not a security control
# (a program with a shell of its own gets around it). sudo logs every root
# command by itself. A line whose first word is no command is not logged:
# it is most often a password typed at the prompt by mistake (review S2);
# a line that starts with a space is not logged either.

HISTFILE=
HISTSIZE=1000
HISTCONTROL=ignorespace
# alpd ends the session after the console's "Lock after" time without
# typing; this is the last stop when alpd cannot.
readonly TMOUT=1800

__alp_seen=
__alp_log() {
    local line n cmd
    line=$(HISTTIMEFORMAT='' builtin history 1) || return 0
    read -r n cmd <<<"$line"
    [[ -n $n && $n != "$__alp_seen" ]] || return 0
    __alp_seen=$n
    type -t -- "${cmd%% *}" >/dev/null 2>&1 || return 0
    logger -t alp-admin-shell -- "command: $cmd"
}
readonly -f __alp_log
readonly PROMPT_COMMAND=__alp_log

PS1='alp-admin \w \$ '
echo "ALP-OS maintenance terminal."
echo "Commands you run here are kept in the system log."
echo "For administrator rights: sudo <command> (asks your ALP-OS Password)."
echo "Hide this window with its Hide button; Ctrl+Alt+Shift+T brings it back."
echo "Type 'exit' to end. It also ends when the screen locks, after the"
echo "screen's lock time without typing, and after one hour, even while a"
echo "command still runs: do not start long repairs or copies here."
