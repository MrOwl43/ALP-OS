#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Scripted walk of the first setup screens in the local VM, on any host: boot the image
headless, wait for Welcome, press Continue (Network), press Back (Welcome). Checks a few
pixels, so no OCR and no extra packages. Screenshots go to the output folder.

Usage: tests/vm/t-local-screen.py <disk-image(.img or .img.xz)> [out-dir]
Env:   ALP_UI_WAIT=<s>  longest wait for each screen (default 600); run-local.py env too.
       ALP_VM_DIR=<dir> works in <dir>/t-local-screen and starts clean there; a VM kept in
                        <dir> itself is never touched.
"""
import os
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / 'lib'))
import vmctl  # noqa: E402

# Points on the 1280x800 screen of ALP-OS 0.3 (dark at first, as in demo 0.28): the page
# between a 52-pixel top bar and a bottom bar from y=724 that holds Back and Continue on
# every setup page.
PAGE = (1270, 300)           # the page's empty right edge
BAR = (1275, 795)            # the bottom bar, right of its buttons
BACK_FILL = (30, 745)        # empty bar on Welcome, the grey Back button on Network
CONTINUE_FILL = (1104, 745)  # the blue Continue button, left of its word
CONTINUE = (1150, 762)
BACK = (77, 762)


def pixels(path):
    """RGB rows of an 8-bit, non-interlaced RGB/RGBA PNG."""
    data = Path(path).read_bytes()
    pos, idat = 8, b''
    while pos < len(data):
        size, kind = struct.unpack('>I4s', data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + size]
        if kind == b'IHDR':
            width, height, depth, colour = struct.unpack('>IIBB', body[:10])
            assert depth == 8 and colour in (2, 6), f'unexpected PNG format {depth}/{colour}'
            step = 3 if colour == 2 else 4
        elif kind == b'IDAT':
            idat += body
        pos += 12 + size
    raw, stride = zlib.decompress(idat), width * step
    rows, prev = [], bytearray(stride)
    for y in range(height):
        start = y * (stride + 1)
        kind, row = raw[start], bytearray(raw[start + 1:start + 1 + stride])
        for i in range(stride):
            a = row[i - step] if i >= step else 0
            b = prev[i]
            c = prev[i - step] if i >= step else 0
            if kind == 1:
                row[i] = (row[i] + a) & 255
            elif kind == 2:
                row[i] = (row[i] + b) & 255
            elif kind == 3:
                row[i] = (row[i] + (a + b) // 2) & 255
            elif kind == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                row[i] = (row[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        rows.append(row)
        prev = row
    return lambda x, y: tuple(rows[y][x * step:x * step + 3])


def near(rgb, value):
    """A grey within 5 of value. The bars are 28, the page 36, Back 58; a console is 0."""
    return all(abs(v - value) <= 5 for v in rgb)


def blue(rgb):  # the Continue button's fill; dimmed while it cannot be pressed
    return rgb[2] >= 180 and rgb[0] <= 80


def desktop(px):  # alp-screen is up: its page above its bottom bar
    page, bar = px(*PAGE), px(*BAR)
    return near(page, 36) and near(bar, 28) and page[0] > bar[0]


def welcome(px):
    return desktop(px) and near(px(*BACK_FILL), 28) and blue(px(*CONTINUE_FILL))


def network(px):
    return desktop(px) and near(px(*BACK_FILL), 58) and blue(px(*CONTINUE_FILL))


class Screen:
    def __init__(self, vm, state, out):
        self.vm, self.state, self.out, self.q = vm, state, out, None
        self.wait_s = int(os.environ.get('ALP_UI_WAIT', '600'))
        self.tick = 0

    def connect(self):
        deadline = time.time() + 120
        while time.time() < deadline:
            if self.vm.poll() is not None:
                sys.exit(f'FAIL: the VM stopped (exit {self.vm.returncode})')
            addr = self.state / 'qmp.addr'
            if addr.is_file():
                try:
                    self.q = vmctl.Qmp(addr.read_text())
                    return
                except OSError:
                    pass
            time.sleep(2)
        sys.exit('FAIL: no control socket after 120s')

    def click(self, x, y):
        vmctl.click(self.q, x, y)

    def expect(self, name, check, retry=None):
        """Wait until check(pixels) holds twice in a row; nudge so the guest repaints."""
        start, hits, retried, up = time.time(), 0, False, False
        png = self.out / f'{name}.png'
        while time.time() - start < self.wait_s:
            if self.vm.poll() is not None:
                sys.exit(f'FAIL: the VM stopped (exit {self.vm.returncode})')
            # No input before the desktop is up: pointer events during boot left the
            # guest on its text console (seen 2026-12-22).
            if up:
                self.tick += 1
                vmctl.pointer(self.q, 640, 796 - 2 * (self.tick % 2))
            time.sleep(3)
            vmctl.shot(self.q, str(png))
            px = pixels(png)
            up = up or desktop(px)
            hits = hits + 1 if check(px) else 0
            if hits == 2:
                print(f'ok:   {name} after {int(time.time() - start)}s', flush=True)
                return
            if retry and not retried and time.time() - start > self.wait_s / 2:
                retried = True
                self.click(*retry)
        sys.exit(f'FAIL: {name} not on screen after {self.wait_s}s (see {png})')


def main(argv):
    if not argv:
        sys.exit(__doc__)
    image = Path(argv[0]).resolve()
    out = Path(argv[1] if len(argv) > 1 else 'out/qa/local-screen').resolve()
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='alpvm-') as tmp:
        # Its own folder, also inside ALP_VM_DIR: --reset below deletes the image's saved
        # state, which must never be the VM someone keeps with run-local.py.
        base = os.environ.get('ALP_VM_DIR')
        vm_dir = (Path(base) / 't-local-screen' if base else Path(tmp)).resolve()
        name = image.stem if image.suffix == '.xz' else image.name
        env = dict(os.environ, ALP_HEADLESS='1', ALP_VM_DIR=str(vm_dir))
        env.setdefault('ALP_SSH_PORT', '3655')
        vm = subprocess.Popen([sys.executable, str(HERE / 'run-local.py'), '--reset', str(image)], env=env)
        screen = Screen(vm, vm_dir / name, out)
        try:
            # --reset removes the state folder first; wait for the VM's own qmp.addr.
            time.sleep(5)
            screen.connect()
            screen.expect('1-welcome', welcome)
            screen.click(*CONTINUE)
            screen.expect('2-network', network, retry=CONTINUE)
            screen.click(*BACK)
            screen.expect('3-back-to-welcome', welcome, retry=BACK)
            print('PASS: T-LOCAL-SCREEN (Welcome, Continue, Back)')
        finally:
            if screen.q is not None and vm.poll() is None:
                try:
                    screen.q.call('quit')
                except (OSError, ValueError, SystemExit):
                    pass
            try:
                vm.wait(30)
            except subprocess.TimeoutExpired:
                vm.kill()


if __name__ == '__main__':
    main(sys.argv[1:])
