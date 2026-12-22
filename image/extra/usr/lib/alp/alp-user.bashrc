# shellcheck shell=bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Settings of the Terminal's limited user (ADR 0047), started by alpd as
# alp-user in a window on the screen. The user's own ~/.bashrc on the
# archive is read after these lines, so the user may change the prompt,
# aliases and so on: it is their own space. Nothing here is a security
# control (the limits are the user's rights, the units and the firewall).
# No history file: a typed command can hold a password (ADR 0062). The arrow
# keys still bring back the lines of this window. Exported: also for a shell
# started from here.
export HISTFILE=
# The session ends after an hour (the unit) or 30 minutes without typing.
readonly TMOUT=1800
PS1='\u@alparchive \w \$ '
echo "ALPArchive Terminal. Your own space on the archive: $HOME"
echo "The system is read-only here and there is no administrator access."
echo "Containers: podman (rootless). Started with 'podman run -d' or as"
echo "Quadlet units in ~/.config/containers/systemd, they keep running"
echo "after this window closes, until the archive is closed."
echo "Services you run here can use ports 20000-20099 on your home network"
echo "(publish them on those ports, for example 'podman run -p 20000:80 ...')."
echo "Type 'exit' to end. It also ends when the screen locks and after one hour."
# shellcheck disable=SC1091 # the user's own file, on the archive
[[ -f $HOME/.bashrc ]] && . "$HOME/.bashrc"
