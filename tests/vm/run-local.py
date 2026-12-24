#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Local test VM on macOS, Windows or Linux: a window (or headless), two data disks and
state that survives between runs. For automated CI tests use run-vm.sh.

Usage: tests/vm/run-local.py [--reset] <disk-image(.img or .img.xz)>
  --reset   delete this image's saved state (system overlay, data disks, firmware
            settings, TPM) and start clean
Env:   ALP_RAM=<size>      guest memory (default 4G, the ALP-OS minimum)
       ALP_DATA_SIZE=<s>   each data disk, sparse (default 80G: the installer wants 64G+)
       ALP_DISKS=<list>    data disks attached (default "1 2"); "1 3:72G" leaves disk 2
                           out (broken or pulled) and adds a third, smaller one
       ALP_VM_DIR=<dir>    where state lives (default <workspace>/builds/vm-local)
       ALP_HEADLESS=1      no window; drive it with tests/lib/vmctl.py
       ALP_TPM=1           virtual TPM 2.0 (swtpm; not on Windows)
       ALP_SSH_PORT=<n>    host port forwarded to guest port 22 (default 3622)
       ALP_QMP_PORT=<n>    control port on Windows (default 4455; elsewhere a socket file)
       ALP_ACCEL=<a>       override: kvm, hvf, whpx or tcg
       ALP_CPU=<model>     override the CPU model
       ALP_QEMU_ARGS=<a>   extra QEMU arguments, whitespace-separated
State is kept per image name in <ALP_VM_DIR>/<name>/. The image is never written (the
system disk is an overlay). <state>/qmp.addr names the control socket for vmctl.py.
"""
import gzip
import lzma
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def fail(msg):
    sys.exit(f'FAIL: {msg}')


def tool(name):
    found = shutil.which(name)
    if not found and os.name == 'nt':
        exe = Path(os.environ.get('ProgramFiles', r'C:\Program Files')) / 'qemu' / f'{name}.exe'
        found = str(exe) if exe.is_file() else None
    return found or fail(f'{name} not found (macOS: brew install qemu; Windows: install QEMU)')


def firmware(qemu):
    if os.environ.get('OVMF_CODE') and os.environ.get('OVMF_VARS'):
        return Path(os.environ['OVMF_CODE']), Path(os.environ['OVMF_VARS'])
    here = Path(qemu).resolve().parent
    for share in (here / 'share', here.parent / 'share' / 'qemu'):
        code = share / 'edk2-x86_64-code.fd'
        if code.is_file():
            return code, share / 'edk2-i386-vars.fd'
    code = Path('/usr/share/OVMF/OVMF_CODE_4M.fd')
    if code.is_file():
        return code, Path('/usr/share/OVMF/OVMF_VARS_4M.fd')
    fail('no UEFI firmware found; set OVMF_CODE and OVMF_VARS')


def accel_args():
    system, machine = platform.system(), platform.machine().lower()
    x86 = machine in ('x86_64', 'amd64')
    choice = os.environ.get('ALP_ACCEL')
    if not choice:
        if system == 'Linux' and os.access('/dev/kvm', os.W_OK):
            choice = 'kvm'
        elif system == 'Darwin' and x86:
            choice = 'hvf'
        elif system == 'Windows' and x86:
            choice = 'whpx'
        else:
            choice = 'tcg'
    cpu = os.environ.get('ALP_CPU') or {'kvm': 'host', 'hvf': 'host', 'whpx': 'Westmere-v2'}.get(choice, 'max')
    args = ['-accel', choice]
    if choice == 'whpx':  # QEMU takes the next one when Windows Hypervisor Platform is off
        args += ['-accel', 'tcg']
    return args + ['-cpu', cpu]


def main(argv):
    reset = argv[:1] == ['--reset']
    if reset:
        argv = argv[1:]
    if len(argv) != 1:
        sys.exit(__doc__)
    image = Path(argv[0]).resolve()
    if not image.is_file():
        fail(f'image not found: {image}')
    env = os.environ
    here = Path(__file__).resolve().parent
    vm_dir = Path(env.get('ALP_VM_DIR') or here.parents[2] / 'builds' / 'vm-local').resolve()
    if image.suffix == '.xz':
        raw = vm_dir / 'images' / image.stem
        if not raw.is_file():
            raw.parent.mkdir(parents=True, exist_ok=True)
            print(f'Unpacking {image.name} ...', flush=True)
            part = raw.with_name(raw.name + '.part')
            with lzma.open(image) as src, part.open('wb') as dst:
                shutil.copyfileobj(src, dst, 1 << 22)
            part.replace(raw)
        image = raw
    qemu, qemu_img = tool('qemu-system-x86_64'), tool('qemu-img')
    code, vars_template = firmware(qemu)
    state = vm_dir / image.name
    if reset and state.exists():
        shutil.rmtree(state)
        print(f'State deleted: {state}')
    state.mkdir(parents=True, exist_ok=True)
    if not (state / 'vars.fd').exists():
        if vars_template.is_file():
            shutil.copyfile(vars_template, state / 'vars.fd')
        else:  # some Windows QEMU packages leave it out: see firmware/README.md
            with gzip.open(here / 'firmware' / 'edk2-i386-vars.fd.gz') as src:
                (state / 'vars.fd').write_bytes(src.read())

    def create(name, *args):
        disk = state / name
        if not disk.exists():
            subprocess.run([qemu_img, 'create', '-q', '-f', 'qcow2', *args[:-1], str(disk), args[-1]], check=True)

    create('system.qcow2', '-F', 'raw', '-b', str(image), '16G')
    data_size = env.get('ALP_DATA_SIZE', '80G')
    data = [d.partition(':') for d in env.get('ALP_DISKS', '1 2').split()]
    for n, _, size in data:
        if n not in ('1', '2', '3', '4'):
            fail(f'ALP_DISKS: disk numbers are 1 to 4, not {n!r}')
        create(f'data{n}.qcow2', size or data_size)

    # A Unix socket path holds about 100 bytes; deep state folders go over that.
    socks = state
    if os.name != 'nt' and len(str(state / 'swtpm.sock')) > 100:
        socks = Path(tempfile.mkdtemp(prefix='alpvm-', dir='/tmp'))  # private (0700)
    if os.name == 'nt':
        addr = f"127.0.0.1:{env.get('ALP_QMP_PORT', '4455')}"
        qmp = f'tcp:{addr},server=on,wait=off'
    else:
        addr = str(socks / 'qmp.sock')
        Path(addr).unlink(missing_ok=True)
        qmp = f'unix:{addr},server=on,wait=off'
    (state / 'qmp.addr').write_text(addr)
    display = 'none' if env.get('ALP_HEADLESS') == '1' else ('cocoa' if sys.platform == 'darwin' else 'gtk')

    args = [qemu, '-machine', 'q35', *accel_args(), '-smp', '2', '-m', env.get('ALP_RAM', '4G'),
            '-drive', f'if=pflash,format=raw,readonly=on,file={code}',
            '-drive', f"if=pflash,format=raw,file={state / 'vars.fd'}"]
    # Every disk has a serial: without one the guest has no /dev/disk/by-id name and the
    # installer stops at step 0 (ALP-INST-403).
    for name, serial, extra in [('system', 'ALPSYS001', ',bootindex=0')] + [
            (f'data{n}', f'ALPDATA00{n}', '') for n, _, _ in data]:
        ident = 'sys' if name == 'system' else name
        args += ['-drive', f"if=none,id={ident},format=qcow2,file={state / (name + '.qcow2')}",
                 '-device', f'virtio-blk-pci,drive={ident},serial={serial}{extra}']
    args += ['-device', 'virtio-vga', '-display', display, '-qmp', qmp,
             '-device', 'qemu-xhci', '-device', 'usb-kbd', '-device', 'usb-tablet',
             '-nic', f"user,hostfwd=tcp:127.0.0.1:{env.get('ALP_SSH_PORT', '3622')}-:22"]

    swtpm = None
    if env.get('ALP_TPM') == '1':
        if os.name == 'nt' or not shutil.which('swtpm'):
            fail('ALP_TPM=1 needs swtpm (not available on Windows)')
        (state / 'tpm').mkdir(exist_ok=True)
        sock = socks / 'swtpm.sock'
        sock.unlink(missing_ok=True)
        swtpm = subprocess.Popen(['swtpm', 'socket', '--tpm2', '--tpmstate', f"dir={state / 'tpm'}",
                                  '--ctrl', f'type=unixio,path={sock}'])
        for _ in range(50):
            if sock.exists():
                break
            time.sleep(0.1)
        args += ['-chardev', f'socket,id=chrtpm,path={sock}', '-tpmdev', 'emulator,id=tpm0,chardev=chrtpm',
                 '-device', 'tpm-tis,tpmdev=tpm0']
    args += env.get('ALP_QEMU_ARGS', '').split()

    print(f'State: {state}\nControl: {addr}  (python tests/lib/vmctl.py shot out.png)', flush=True)
    proc = subprocess.Popen(args)
    try:
        return proc.wait()
    except KeyboardInterrupt:
        return 0
    finally:
        if proc.poll() is None:
            proc.kill()
        if swtpm:
            swtpm.kill()
        if socks != state:
            shutil.rmtree(socks, ignore_errors=True)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
