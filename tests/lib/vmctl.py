#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Drive a running local VM through its QEMU control socket (QMP): screenshots,
keys, typing and mouse clicks. For interactive checks of screen flow, back
buttons and so on; start the VM with tests/vm/run-local.py (it opens the socket).
The socket is a file, or host:port on Windows.

Usage: vmctl.py [--sock PATH] <command> ...
  shot FILE.png            save a screenshot (PNG)
  settle FILE.png [SECS]   wait until the screen stops changing (default max 120 s),
                           then save it (nudges the pointer so the guest repaints);
                           use after a click, the guest is slow
  key KEY [KEY ...]        press keys: ret esc tab left alt-left ctrl+alt+f2 ...
                           (QEMU key names; '+' or '-' joins a chord)
  hold KEY SECS            hold one key down (for "hold Enter for five seconds")
  drag X1 Y1 X2 Y2         press at X1,Y1, move to X2,Y2 in steps, release (sliders)
  type TEXT                type text (US keyboard, ASCII)
  click X Y [left|right]   click at pixel X,Y of the last screenshot's size
  move X Y                 move the pointer (hover)
  scroll up|down [N]       mouse wheel
Socket: --sock, else $ALP_QMP_SOCK, else the only qmp.addr under
<workspace>/builds/vm-local/ (or $ALP_VM_DIR).
"""
import glob
import json
import os
import re
import socket
import struct
import sys
import tempfile
import time

SHIFTED = dict(zip('~!@#$%^&*()_+{}|:"<>?', '`1234567890-=[]\\;\',./'))
NAMED = {' ': 'spc', '\n': 'ret', '\t': 'tab', '-': 'minus', '=': 'equal', '[': 'bracket_left',
         ']': 'bracket_right', '\\': 'backslash', ';': 'semicolon', "'": 'apostrophe',
         '`': 'grave_accent', ',': 'comma', '.': 'dot', '/': 'slash'}


def find_sock(arg):
    if arg:
        return arg
    if os.environ.get('ALP_QMP_SOCK'):
        return os.environ['ALP_QMP_SOCK']
    here = os.path.dirname(os.path.realpath(__file__))
    base = os.environ.get('ALP_VM_DIR') or os.path.realpath(os.path.join(here, '..', '..', '..', 'builds', 'vm-local'))
    addrs = glob.glob(os.path.join(base, '*', 'qmp.addr'))
    if len(addrs) != 1:
        sys.exit(f'vmctl: need --sock (found {len(addrs)} VMs under {base})')
    with open(addrs[0]) as f:
        return f.read().strip()


class Qmp:
    def __init__(self, path):
        tcp = re.fullmatch(r'([\w.]+):(\d+)', path)
        if tcp:
            self.s = socket.create_connection((tcp[1], int(tcp[2])), 30)
        else:
            self.s = socket.socket(socket.AF_UNIX)
            self.s.settimeout(30)
            self.s.connect(path)
        self.f = self.s.makefile('rw')
        json.loads(self.f.readline())  # greeting
        self.call('qmp_capabilities')

    def call(self, cmd, **args):
        self.f.write(json.dumps({'execute': cmd, 'arguments': args}) + '\n')
        self.f.flush()
        while True:  # skip events
            r = json.loads(self.f.readline())
            if 'event' in r:
                continue
            if 'error' in r:
                sys.exit(f"vmctl: {cmd}: {r['error']['desc']}")
            return r.get('return')

    def events(self, evs):
        self.call('input-send-event', events=evs)


def key_event(qcode, down):
    return {'type': 'key', 'data': {'down': down, 'key': {'type': 'qcode', 'data': qcode}}}


def press(q, chord):
    # 'ctrl+alt+f2' / 'alt-left': split on '+', or on '-' except a lone key named 'minus'
    keys = chord.split('+') if '+' in chord else ([chord] if chord == 'minus' else chord.split('-'))
    keys = [{'return': 'ret', 'enter': 'ret', 'escape': 'esc', 'space': 'spc'}.get(k, k) for k in keys]
    q.events([key_event(k, True) for k in keys])
    q.events([key_event(k, False) for k in reversed(keys)])
    time.sleep(0.05)


def type_text(q, text):
    for ch in text:
        if ch.isupper():
            press(q, 'shift+' + ch.lower())
        elif ch in SHIFTED:
            base = SHIFTED[ch]
            press(q, 'shift+' + NAMED.get(base, base))
        else:
            press(q, NAMED.get(ch, ch))


def png_size(path):
    with open(path, 'rb') as f:
        head = f.read(24)
    if head[:8] != b'\x89PNG\r\n\x1a\n':
        sys.exit('vmctl: screendump is not a PNG')
    return struct.unpack('>II', head[16:24])


def shot(q, out):
    out = os.path.abspath(out)
    q.call('screendump', filename=out, format='png')
    return png_size(out)


def pointer(q, x, y):
    with tempfile.TemporaryDirectory() as d:
        w, h = shot(q, os.path.join(d, 's.png'))
    ax = {'type': 'abs', 'data': {'axis': 'x', 'value': round(x * 32767 / max(w - 1, 1))}}
    ay = {'type': 'abs', 'data': {'axis': 'y', 'value': round(y * 32767 / max(h - 1, 1))}}
    q.events([ax, ay])


def button(q, name, down):
    return {'type': 'btn', 'data': {'down': down, 'button': name}}


def click(q, x, y, name='left'):
    pointer(q, x, y)
    time.sleep(0.4)  # GTK ignores a press that arrives with the pointer
    q.events([button(q, name, True)])
    time.sleep(0.15)
    q.events([button(q, name, False)])


def main(argv):
    sock = None
    if argv[:1] == ['--sock']:
        sock, argv = argv[1], argv[2:]
    if not argv:
        sys.exit(__doc__)
    cmd, args = argv[0], argv[1:]
    q = Qmp(find_sock(sock))
    if cmd == 'shot' and len(args) == 1:
        w, h = shot(q, args[0])
        print(f'{args[0]} {w}x{h}')
    elif cmd == 'settle' and args:
        deadline = time.time() + (int(args[1]) if len(args) > 1 else 120)
        prev = None
        n = 0
        while True:
            # The guest screen repaints only on input (it stops mid-animation
            # otherwise): nudge the pointer at the bottom edge before each look.
            pointer(q, 640, 796 - 2 * (n % 2))
            n += 1
            time.sleep(2)
            w, h = shot(q, args[0])
            cur = open(args[0], 'rb').read()
            if cur == prev or time.time() > deadline:
                break
            prev = cur
            time.sleep(3)
        print(f'{args[0]} {w}x{h}' + ('' if cur == prev else ' (still changing)'))
    elif cmd == 'key' and args:
        for k in args:
            press(q, k)
    elif cmd == 'hold' and len(args) == 2:
        k = {'return': 'ret', 'enter': 'ret'}.get(args[0], args[0])
        q.events([key_event(k, True)])
        time.sleep(float(args[1]))
        q.events([key_event(k, False)])
    elif cmd == 'drag' and len(args) == 4:
        x1, y1, x2, y2 = map(int, args)
        pointer(q, x1, y1)
        time.sleep(0.4)
        q.events([button(q, 'left', True)])
        for i in range(1, 11):
            pointer(q, x1 + (x2 - x1) * i // 10, y1 + (y2 - y1) * i // 10)
            time.sleep(0.2)
        q.events([button(q, 'left', False)])
    elif cmd == 'type' and len(args) == 1:
        type_text(q, args[0])
    elif cmd == 'click' and len(args) >= 2:
        click(q, int(args[0]), int(args[1]), args[2] if len(args) > 2 else 'left')
    elif cmd == 'move' and len(args) == 2:
        pointer(q, int(args[0]), int(args[1]))
    elif cmd == 'scroll' and args:
        b = 'wheel-up' if args[0] == 'up' else 'wheel-down'
        for _ in range(int(args[1]) if len(args) > 1 else 1):
            q.events([button(q, b, True)])
            q.events([button(q, b, False)])
    else:
        sys.exit(__doc__)


if __name__ == '__main__':
    main(sys.argv[1:])
