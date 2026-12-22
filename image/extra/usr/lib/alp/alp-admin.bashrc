# shellcheck shell=bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Fixed settings of the maintenance terminal (ADR 0043, ADR 0047), started
# by alpd as `admin` in a window on the screen after the ALP-OS Password.
#
# The command log is a record kept in good faith, not a security control
# (a program with a shell of its own gets around it). It has the name of the
# program and nothing else of the line (ADR 0062): what follows the name can
# be a password. A line whose first word is no command is not logged at all:
# it is most often a password typed at the prompt by mistake (review S2);
# a line that starts with a space is not logged either. sudo's own log is
# off for the same reason (/etc/sudoers.d/alp-admin).

HISTFILE=
HISTSIZE=1000
HISTCONTROL=ignorespace
# alpd ends the session after the console's "Lock after" time without
# typing; this is the last stop when alpd cannot.
readonly TMOUT=1800

# The name of the program of the last line ("sudo" with the program it runs),
# never its arguments.
__alp_seen=
__alp_log() {
    local line n first rest
    line=$(HISTTIMEFORMAT='' builtin history 1) || return 0
    read -r n first rest <<<"$line"
    [[ -n $n && $n != "$__alp_seen" ]] || return 0
    __alp_seen=$n
    case $(type -t -- "$first" 2>/dev/null) in
        file | builtin) ;;
        *) return 0 ;;
    esac
    first=${first##*/}
    if [[ $first == sudo ]]; then
        rest=${rest%%[[:space:]]*}
        [[ $(type -t -- "$rest" 2>/dev/null) == file ]] && first="sudo ${rest##*/}"
    fi
    logger -t alp-admin-shell -- "program: $first"
}
readonly -f __alp_log
readonly PROMPT_COMMAND=__alp_log

PS1='alp-admin \w \$ '
echo "ALP-OS maintenance terminal."
echo "The names of the programs you run here are kept in the system log,"
echo "never what you type after them."
echo "For administrator rights: sudo <command> (asks your ALP-OS Password)."
echo "Hide this window with its Hide button; Ctrl+Alt+Shift+T brings it back."
echo "Type 'exit' to end. It also ends when the screen locks, after the"
echo "screen's lock time without typing, and after one hour, even while a"
echo "command still runs: do not start long repairs or copies here."
