#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Ask "where is <name>?" over mDNS on a guest's network card, from the host.

The guest card is a QEMU `-netdev dgram` card: QEMU sends every Ethernet
frame the guest writes to the host's UDP port LISTEN, and puts every UDP
datagram that arrives from the host on the wire as one frame. This script
writes a complete mDNS query frame (Ethernet, IPv4 with TTL 255, UDP 5353
to 224.0.0.251:5353) with a chosen source address, and reads the guest's
frames for an mDNS answer with an A record for the name (T-NET-01,
ADR 0031). No root, no tap device, only the Python standard library.

Usage:
  mdns-probe.py LISTEN_PORT QEMU_PORT SOURCE_IP NAME SECONDS
      prints "ANSWER <name> <address>" per answer; exit 0 if one came,
      1 if none came within SECONDS
  mdns-probe.py --self-test
"""

import socket
import struct
import sys
import time

MDNS_MAC = bytes.fromhex("01005e0000fb")
HOST_MAC = bytes.fromhex("5254000031fe")
MDNS_IP = "224.0.0.251"


def checksum(data: bytes) -> int:
    if len(data) % 2:
        data += b"\0"
    s = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while s >> 16:
        s = (s & 0xFFFF) + (s >> 16)
    return ~s & 0xFFFF


def encode_name(name: str) -> bytes:
    out = b""
    for label in name.rstrip(".").split("."):
        raw = label.encode("ascii")
        if not 0 < len(raw) < 64:
            raise ValueError(f"bad label in {name!r}")
        out += bytes([len(raw)]) + raw
    return out + b"\0"


def query_frame(src_ip: str, name: str, ident: int = 0) -> bytes:
    # One question, type A, class IN, multicast answer wanted (QM).
    dns = struct.pack("!6H", ident, 0, 1, 0, 0, 0) + encode_name(name) + struct.pack("!2H", 1, 1)
    udp = struct.pack("!4H", 5353, 5353, 8 + len(dns), 0) + dns  # checksum 0: none (IPv4)
    ip = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + len(udp), 0, 0x4000, 255, 17, 0,
                     socket.inet_aton(src_ip), socket.inet_aton(MDNS_IP))
    ip = ip[:10] + struct.pack("!H", checksum(ip)) + ip[12:]
    return MDNS_MAC + HOST_MAC + b"\x08\x00" + ip + udp


def read_name(msg: bytes, off: int) -> tuple[str, int]:
    labels, end, jumps = [], None, 0
    while True:
        n = msg[off]
        if n & 0xC0 == 0xC0:
            if end is None:
                end = off + 2
            off = ((n & 0x3F) << 8) | msg[off + 1]
            jumps += 1
            if jumps > 32:
                raise ValueError("name pointer loop")
            continue
        off += 1
        if n == 0:
            break
        labels.append(msg[off:off + n].decode("ascii", "replace"))
        off += n
    return ".".join(labels).lower(), (end if end is not None else off)


def answers(frame: bytes) -> list[tuple[str, str]]:
    """A records in an mDNS response carried by this Ethernet frame."""
    try:
        if len(frame) < 42 or frame[12:14] != b"\x08\x00" or frame[14] >> 4 != 4:
            return []
        ihl = (frame[14] & 0x0F) * 4
        ip = frame[14:]
        if ip[9] != 17:
            return []
        udp = ip[ihl:]
        sport, dport = struct.unpack("!2H", udp[:4])
        if sport != 5353:
            return []
        msg = udp[8:]
        ident, flags, qd, an, ns, ar = struct.unpack("!6H", msg[:12])
        if not flags & 0x8000:
            return []  # a query, not an answer
        off = 12
        for _ in range(qd):
            _, off = read_name(msg, off)
            off += 4
        out = []
        for _ in range(an + ns + ar):
            name, off = read_name(msg, off)
            rtype, _rclass, _ttl, rdlen = struct.unpack("!2HIH", msg[off:off + 10])
            off += 10
            if rtype == 1 and rdlen == 4:
                out.append((name, socket.inet_ntoa(msg[off:off + 4])))
            off += rdlen
        return out
    except (IndexError, struct.error, ValueError):
        return []


def probe(listen: int, qemu: int, src_ip: str, name: str, seconds: float) -> int:
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("127.0.0.1", listen))
    s.settimeout(0.2)
    # Drop what the guest sent before the question (its own announcements).
    try:
        while True:
            s.recv(65535)
    except socket.timeout:
        pass
    deadline = time.monotonic() + seconds
    next_send, sent, found = 0.0, 0, False
    while time.monotonic() < deadline:
        if sent < 3 and time.monotonic() >= next_send:
            s.sendto(query_frame(src_ip, name), ("127.0.0.1", qemu))
            sent += 1
            next_send = time.monotonic() + 1.5
        try:
            frame = s.recv(65535)
        except socket.timeout:
            continue
        for n, a in answers(frame):
            if n == name.lower().rstrip("."):
                print(f"ANSWER {n} {a}", flush=True)
                found = True
        if found:
            break
    return 0 if found else 1


def self_test() -> int:
    q = query_frame("192.168.77.2", "alparchive.local")
    ip = q[14:34]
    assert checksum(ip) == 0, "IPv4 header checksum"
    assert ip[8] == 255 and socket.inet_ntoa(ip[16:20]) == MDNS_IP
    assert answers(q) == [], "a query is not an answer"
    # A response as avahi sends it: the question name, then the answer name
    # as a pointer to it (compression).
    name = encode_name("alparchive.local")
    dns = struct.pack("!6H", 0, 0x8400, 1, 1, 0, 0) + name + struct.pack("!2H", 1, 1)
    dns += b"\xc0\x0c" + struct.pack("!2HIH", 1, 0x8001, 120, 4) + socket.inet_aton("192.168.77.1")
    udp = struct.pack("!4H", 5353, 5353, 8 + len(dns), 0) + dns
    iph = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + len(udp), 0, 0, 255, 17, 0,
                      socket.inet_aton("192.168.77.1"), socket.inet_aton(MDNS_IP))
    frame = MDNS_MAC + bytes(6) + b"\x08\x00" + iph + udp
    assert answers(frame) == [("alparchive.local", "192.168.77.1")], answers(frame)
    assert answers(frame[:50]) == [], "a cut frame is ignored"
    # Over real UDP sockets, as QEMU would carry it.
    a = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    a.bind(("127.0.0.1", 0))
    fake_guest = a.getsockname()[1]
    b = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    b.bind(("127.0.0.1", 0))
    listen = b.getsockname()[1]
    b.close()
    import threading

    def guest():
        a.settimeout(5)
        got, peer = a.recvfrom(65535)
        assert got[30:34] == socket.inet_aton(MDNS_IP)
        a.sendto(frame, ("127.0.0.1", listen))
    t = threading.Thread(target=guest)
    t.start()
    rc = probe(listen, fake_guest, "192.168.77.2", "alparchive.local", 5)
    t.join()
    assert rc == 0, "probe found the answer"
    print("PASS: mdns-probe self-test")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        sys.exit(self_test())
    if len(sys.argv) != 6:
        sys.exit(__doc__)
    sys.exit(probe(int(sys.argv[1]), int(sys.argv[2]), sys.argv[3], sys.argv[4], float(sys.argv[5])))
