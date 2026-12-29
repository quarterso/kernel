#!/usr/bin/env python3
"""Makes the captures of the decode, packets and sniff tests, from the wire formats and not from the app's code.
Every value the tests expect is one that is put in here. CRC-15 (CAN) is worked as polynomial long division, CRC-24
(BLE) in the most-significant-first form with the bytes turned round; the app uses other forms. Run in this folder."""
import struct

def csv(name, head, rows):
    with open(name, "w") as f:
        f.write(head + "\n")
        last = None
        for t, *w in rows:
            if w != last:
                f.write("%.9f,%s\n" % (t, ",".join(str(x) for x in w)))
                last = w

# ---- UART, 9600 baud 8N1: "Hi" then 0x00
def uart(name, data, stop_ok=True, tail=True):
    bit = 1 / 9600
    rows, t = [(0.0, 1)], 0.001
    for i, b in enumerate(data):
        bits = [0] + [(b >> k) & 1 for k in range(8)] + [1 if stop_ok or i else 0]
        for v in bits:
            rows.append((t, v)); t += bit
        rows.append((t, 1)); t += 3 * bit
    if tail:
        rows.append((t + 0.001, 0)); rows.append((t + 0.001 + bit / 10, 1))  # keeps the file going
    with open(name, "w") as f:
        f.write("Time [s],RX\n")
        last = None
        for t, v in rows:
            if v != last or t > 0.001 + len(data) * 13 * bit:
                f.write("%.9f,%d\n" % (t, v)); last = v

uart("uart.csv", [0x48, 0x69, 0x00], tail=False)
open("uart.csv", "a").write("0.006000000,1\n")
uart("uart_framing.csv", [0x55], stop_ok=False, tail=False)
open("uart_framing.csv", "a").write("0.006000000,1\n")

# ---- I2C: write 0x75 to 0x68, repeated start, read 0x71 (NACK ends the read); then 0x23 answers nothing
def i2c(name, transfers):
    rows, t = [], 0.0
    def put(scl, sda):
        nonlocal t
        rows.append((t, scl, sda)); t += 1e-6
    put(1, 1)
    for tr in transfers:
        put(1, 0); put(0, 0)                               # START
        for k, part in enumerate(tr):
            if k:                                          # repeated START
                put(0, 1); put(1, 1); put(1, 0); put(0, 0)
            for byte, ack in part:
                for bit in [(byte >> i) & 1 for i in range(7, -1, -1)] + [0 if ack else 1]:
                    put(0, bit); put(1, bit); put(0, bit)
        put(0, 0); put(1, 0); put(1, 1)                    # STOP
        put(1, 1)
    csv(name, "Time [s],SCL,SDA", rows)

i2c("i2c.csv", [[[(0xD0, True), (0x75, True)], [(0xD1, True), (0x71, False)]]])
i2c("i2c_nack.csv", [[[(0x46, False)]]])

# ---- SPI mode 0, chip select low: MOSI 9F 00, MISO FF EF
def spi(name, mosi, miso, cut=0):
    rows, t = [(0.0, 0, 0, 0, 1)], 1e-6
    def put(sck, o, i, cs):
        nonlocal t
        rows.append((t, sck, o, i, cs)); t += 1e-6
    put(0, 0, 0, 0)
    bits = [((a >> k) & 1, (b >> k) & 1) for a, b in zip(mosi, miso) for k in range(7, -1, -1)]
    for o, i in bits[: len(bits) - cut]:
        put(0, o, i, 0); put(1, o, i, 0); put(0, o, i, 0)
    put(0, 0, 0, 1)
    csv(name, "Time [s],SCK,MOSI,MISO,CS", rows)

spi("spi.csv", [0x9F, 0x00], [0xFF, 0xEF])
spi("spi_cut.csv", [0x9F, 0x00], [0xFF, 0xEF], cut=3)

# ---- CAN, 500 kbit/s
def bits(v, n):
    return [(v >> i) & 1 for i in range(n - 1, -1, -1)]

def crc15(b):
    r = int("".join(map(str, b)), 2) << 15
    g = 0xC599  # x^15+x^14+x^10+x^8+x^7+x^4+x^3+1
    while r.bit_length() > 15:
        r ^= g << (r.bit_length() - 16)
    return r

def stuff(b):
    out, run, last = [], 0, None
    for v in b:
        out.append(v)
        run = run + 1 if v == last else 1
        last = v
        if run == 5:
            out.append(1 - v); last = 1 - v; run = 1
    return out

def can_frame(ident, data, ext=False, ack=True, flip=False):
    if ext:
        head = [0] + bits(ident >> 18, 11) + [1, 1] + bits(ident & 0x3FFFF, 18) + [0, 0, 0] + bits(len(data), 4)
    else:
        head = [0] + bits(ident, 11) + [0, 0, 0] + bits(len(data), 4)
    body = head + [x for d in data for x in bits(d, 8)]
    crc = crc15(body)
    wire = stuff(body + bits(crc ^ (1 if flip else 0), 15))
    return wire + [1, 0 if ack else 1, 1] + [1] * 7, crc

def can(name, frames):
    bit = 2e-6
    rows, t = [(0.0, 1)], 20e-6
    for f in frames:
        for v in f:
            rows.append((t, v)); t += bit
        t += 11 * bit
    rows.append((t, 1))
    with open(name, "w") as f:
        f.write("Time [s],RX\n")
        last = None
        for i, (t, v) in enumerate(rows):
            if v != last or i == len(rows) - 1:
                f.write("%.9f,%d\n" % (t, v)); last = v

a, ca = can_frame(0x123, [0xDE, 0xAD, 0xBE, 0xEF])
b, cb = can_frame(0x18DAF110, [0x00, 0x00, 0x00], ext=True)
can("can.csv", [a, b])
c, cc = can_frame(0x123, [0x01], flip=True)
d, cd = can_frame(0x124, [0x01], ack=False)
can("can_bad.csv", [c, d])
print("CAN CRC: std 0x%04X ext 0x%04X flipped frame wire 0x%04X real 0x%04X" % (ca, cb, cc ^ 1, cc))

# ---- capture files
def pcap(name, link, pkts):
    with open(name, "wb") as f:
        f.write(struct.pack("<IHHiIII", 0xA1B2C3D4, 2, 4, 0, 0, 65535, link))
        for i, p in enumerate(pkts):
            f.write(struct.pack("<IIII", 1000, i * 1000, len(p), len(p)) + p)

def csum(b):
    if len(b) % 2:
        b += b"\0"
    s = sum(struct.unpack(">%dH" % (len(b) // 2), b))
    while s >> 16:
        s = (s & 0xFFFF) + (s >> 16)
    return ~s & 0xFFFF

DEV, SRV = bytes([192, 168, 1, 50]), bytes([192, 168, 1, 1])
def ip(src, dst, proto, body, bad=False):
    h = struct.pack(">BBHHHBBH4s4s", 0x45, 0, 20 + len(body), 1, 0, 64, proto, 0, src, dst)
    c = csum(h) ^ (0x0101 if bad else 0)
    h = h[:10] + struct.pack(">H", c) + h[12:]
    return b"\x02\0\0\0\0\x01\x02\0\0\0\0\x02\x08\x00" + h + body

def udp(sp, dp, pay):
    return struct.pack(">HHHH", sp, dp, 8 + len(pay), 0) + pay

def tcp(sp, dp, seq, ack, flags, pay=b""):
    return struct.pack(">HHIIBBHHH", sp, dp, seq, ack, 5 << 4, flags, 1000, 0, 0) + pay

def name(n):
    return b"".join(bytes([len(x)]) + x.encode() for x in n.split(".")) + b"\0"

arp = b"\xff" * 6 + b"\x02\0\0\0\0\x02\x08\x06" + struct.pack(">HHBBH6s4s6s4s", 1, 0x800, 6, 4, 1, b"\x02\0\0\0\0\x02", DEV, b"\0" * 6, SRV)
q = struct.pack(">HHHHHH", 7, 0x0100, 1, 0, 0, 0) + name("api.example.test") + b"\0\x01\0\x01"
r = struct.pack(">HHHHHH", 7, 0x8183, 1, 0, 0, 0) + name("api.example.test") + b"\0\x01\0\x01"
mq = b"\x30\x09\x00\x05temp/2" + b"1"
mq = b"\x30" + bytes([2 + 6 + 2]) + b"\x00\x06temp/1" + b"21"
net = [
    arp,
    ip(DEV, SRV, 17, udp(40000, 53, q)),
    ip(SRV, DEV, 17, udp(53, 40000, r)),
    ip(DEV, SRV, 6, tcp(50000, 1883, 100, 0, 0x02)),
    ip(SRV, DEV, 6, tcp(1883, 50000, 900, 101, 0x12)),
    ip(DEV, SRV, 6, tcp(50000, 1883, 101, 901, 0x10)),
    ip(DEV, SRV, 6, tcp(50000, 1883, 101, 901, 0x18, mq)),
    ip(DEV, SRV, 6, tcp(50000, 1883, 101, 901, 0x18, mq)),
    ip(SRV, DEV, 6, tcp(1883, 50000, 901, 101, 0x04)),
]
pcap("net.pcap", 1, net)
pcap("net_badsum.pcap", 1, [ip(DEV, SRV, 17, udp(1, 2, b"x"), bad=True)])
data = open("net.pcap", "rb").read()
open("net_cut.pcap", "wb").write(data[:-5])
print("net: MQTT PUBLISH len", len(mq))

# pcapng, raw IPv6 UDP
def block(kind, body):
    body += b"\0" * (-len(body) % 4)
    return struct.pack("<II", kind, len(body) + 12) + body + struct.pack("<I", len(body) + 12)

v6 = struct.pack(">IHBB16s16s", 0x60000000, 12, 17, 64, bytes.fromhex("fe80" + "0" * 27 + "1"), bytes.fromhex("fe80" + "0" * 27 + "2")) + udp(5000, 6000, b"ping")
open("net6.pcapng", "wb").write(block(0x0A0D0D0A, struct.pack("<IHHq", 0x1A2B3C4D, 1, 0, -1)) + block(1, struct.pack("<HHI", 101, 0, 0)) + block(6, struct.pack("<IIIII", 0, 0, 1, len(v6), len(v6)) + v6))

# ---- BLE over the air
def rev(v, n):
    return int(format(v, "0%db" % n)[::-1], 2)

def ble_crc(init, pdu):
    c = init
    for byte in pdu:
        for i in range(8):
            top = ((c >> 23) & 1) ^ ((byte >> i) & 1)
            c = (c << 1) & 0xFFFFFF
            if top:
                c ^= 0x00065B
    return struct.pack("<I", rev(c, 24))[:3]

ADV = 0x8E89BED6
def ll(aa, head, pay, init=0x555555, spoil=False):
    pdu = bytes([head, len(pay)]) + pay
    c = ble_crc(init, pdu)
    if spoil:
        c = bytes([c[0] ^ 1]) + c[1:]
    return struct.pack("<I", aa) + pdu + c

def mac(s):
    return bytes.fromhex(s.replace(":", ""))[::-1]

def l2(cid, pay, llid=2):
    return struct.pack("<HH", len(pay), cid) + pay

AA, INIT = 0x50654A2D, 0x123456
ad = b"\x02\x01\x06" + b"\x07\x09Sensor"
conn = mac("11:22:33:44:55:66") + mac("AA:BB:CC:DD:EE:01") + struct.pack("<I", AA) + INIT.to_bytes(3, "little") + b"\0" * 15
air = [
    ll(ADV, 0x00, mac("AA:BB:CC:DD:EE:01") + ad),
    ll(ADV, 0x05, conn),
    ll(AA, 0x02, l2(4, b"\x12\x2a\x00\x01\x02"), INIT),
    ll(AA, 0x02, l2(4, b"\x1b\x2b\x00\x19"), INIT),
    ll(AA, 0x03, b"\x02\x08", INIT),
]
pcap("ble.pcap", 251, air)
pcap("ble_crc.pcap", 251, [ll(ADV, 0x00, mac("AA:BB:CC:DD:EE:01") + ad, spoil=True)])
pcap("ble_noconn.pcap", 251, air[2:4])
nordic = air[0]
ev = bytes([10, 0x01, 37, 60, 0, 0, 0, 0, 0, 0])
pcap("ble_nordic.pcap", 272, [struct.pack("<BHBHB", 0, len(ev) + len(nordic), 3, 1, 0x02) + ev + nordic])

# ---- BLE at the host (btsnoop, H4)
def snoop(name, recs):
    with open(name, "wb") as f:
        f.write(b"btsnoop\0" + struct.pack(">II", 1, 1002))
        for i, (flags, p) in enumerate(recs):
            f.write(struct.pack(">IIIIq", len(p), len(p), flags, 0, 0x00DCDDB30F2F8000 + i * 500) + p)

def evt(code, pay):
    return (3, bytes([4, code, len(pay)]) + pay)

def acl(h, sent, att):
    body = l2(4, att)
    return (0 if sent else 1, bytes([2]) + struct.pack("<HH", h | (0x2000 if not sent else 0), len(body)) + body)

def acl_split(h, att):
    body = l2(4, att)
    a, b = body[:3], body[3:]
    return [(1, bytes([2]) + struct.pack("<HH", h | 0x2000, len(a)) + a), (1, bytes([2]) + struct.pack("<HH", h | 0x1000, len(b)) + b)]

peer = mac("AA:BB:CC:DD:EE:01")
snoop("hci.btsnoop", [
    (2, bytes([1, 0x03, 0x0C, 0])),
    evt(0x0E, b"\x01\x03\x0c\x00"),
    evt(0x3E, b"\x01\x00" + struct.pack("<H", 64) + b"\x00\x00" + peer + b"\0" * 7),
    acl(64, True, b"\x0a\x2a\x00"),
    acl(64, False, b"\x01\x0a\x2a\x00\x05"),
    *acl_split(64, b"\x1b\x2b\x00\x19\x1a"),
    evt(0x05, b"\x00" + struct.pack("<H", 64) + b"\x13"),
])

# ---- USB: Linux usbmon (220)
def mon(ident, typ, xfer, ep, status, data, setup=None):
    return struct.pack("<QBBBBHBBqii II 8s iiII", ident, ord(typ), xfer, ep, 5, 1, 0 if setup else ord("-"), 0 if data else ord("<"), 0, 0, status, len(data), len(data), setup or b"\0" * 8, 0, 0, 0, 0) + data

dev_desc = struct.pack("<BBHBBBBHHHBBBB", 18, 1, 0x0200, 2, 0, 0, 64, 0x0483, 0x5740, 0x0200, 1, 2, 3, 1)
string = bytes([2 + 2 * 5, 3]) + "Scope".encode("utf-16-le")
pcap("usb.pcap", 220, [
    mon(1, "S", 2, 0x80, -115, b"", bytes([0x80, 6, 0, 1, 0, 0, 18, 0])),
    mon(1, "C", 2, 0x80, 0, dev_desc),
    mon(2, "S", 2, 0x80, -115, b"", bytes([0x80, 6, 2, 3, 9, 4, 255, 0])),
    mon(2, "C", 2, 0x80, 0, string),
    mon(3, "S", 3, 0x01, -115, b"hi"),
    mon(3, "C", 3, 0x01, -32, b""),
])

# ---- USB: USBPcap (249)
def upc(irp, status, done, ep, xfer, data, stage=None):
    head = 27 if stage is None else 28
    b = struct.pack("<HQIHBHHBBI", head, irp, status, 0, 1 if done else 0, 1, 3, ep, xfer, len(data))
    if stage is not None:
        b += bytes([stage])
    return b + data

pcap("usbpcap.pcap", 249, [
    upc(9, 0, False, 0x80, 2, bytes([0x80, 6, 0, 1, 0, 0, 18, 0]), stage=0),
    upc(9, 0, True, 0x80, 2, dev_desc, stage=3),
    upc(10, 0xC0000004, True, 0x81, 1, b""),
])

# ---- the cases a review found
def can_at(name, frames, bit, gap=11, start=20e-6, lead=()):
    rows, t = [(0.0, 1)], start
    for v in lead:
        rows.append((t, v)); t += bit
    for f in frames:
        for v in f:
            rows.append((t, v)); t += bit
        t += gap * bit
    rows.append((t, 1))
    with open(name, "w") as f:
        f.write("Time [s],RX\n")
        last = None
        for i, (tt, v) in enumerate(rows):
            if v != last or i == len(rows) - 1:
                f.write("%.12f,%d\n" % (tt, v)); last = v

can_at("can_fast.csv", [a, b], 2e-6 * 0.999)
can_at("can_slow.csv", [a, b], 2e-6 * 1.001)
fd = stuff([0] + bits(0x123, 11) + [0, 0, 1, 0, 0, 0] + bits(1, 4) + bits(0xAA, 8)) + [1] * 12
can_at("can_fd.csv", [fd], 2e-6)
can_at("can_glitch.csv", [a], 2e-6, lead=[0] * 7 + [1] * 3)

# a framing error before the trigger (negative time), then a good byte
bit = 1 / 9600
def uart_rows(t, byte, stop):
    out = []
    for v in [0] + [(byte >> k) & 1 for k in range(8)] + [stop]:
        out.append((t, v)); t += bit
    out.append((t, 1))
    return out

csv("uart_neg.csv", "Time [s],RX", [(-0.02, 1)] + uart_rows(-0.01, 0x55, 0) + uart_rows(0.001, 0x41, 1) + [(0.01, 0)])
csv("uart_mid.csv", "Time [s],RX", [(0.0, 0), (0.001, 1)] + uart_rows(0.002, 0x41, 1) + [(0.01, 0)])

# I2C and SPI captures that start inside a transfer
rows = [l.strip().split(",") for l in open("i2c.csv")][1:]
with open("i2c_mid.csv", "w") as f:
    f.write("Time [s],SCL,SDA\n-0.000009,0,1\n-0.000008,1,1\n-0.000007,0,1\n" + "".join(",".join(r) + "\n" for r in rows))
with open("spi_mid.csv", "w") as f:
    f.write("Time [s],SCK,MOSI,MISO,CS\n-0.000009,0,1,1,0\n-0.000008,1,1,1,0\n-0.000007,0,1,1,0\n-0.000006,0,0,0,1\n" + open("spi.csv").read().split("\n", 1)[1])

# Bluetooth: authentication failed, SMP pairing failed, an event nobody reads
snoop("auth.btsnoop", [(3, bytes([4, 0x06, 3, 5, 0x40, 0]))])
snoop("smp.btsnoop", [(1, bytes([2]) + struct.pack("<HH", 64 | 0x2000, 6) + l2(6, b"\x05\x04"))])
snoop("odd.btsnoop", [evt(0x99, b"\x00")])
# after LL_ENC_REQ and LL_START_ENC_REQ the bytes are ciphertext; these happen to look like an ATT error
pcap("ble_enc.pcap", 251, [air[0], air[1], ll(AA, 0x03, b"\x03" + b"\0" * 22, INIT), ll(AA, 0x03, b"\x05", INIT), ll(AA, 0x02, l2(4, b"\x01\x0a\x2a\x00\x05"), INIT)])
# USB: the id of a control request used again for a bulk read
pcap("usb_reuse.pcap", 220, [
    mon(1, "S", 2, 0x80, -115, b"", bytes([0x80, 6, 0, 1, 0, 0, 18, 0])),
    mon(1, "C", 2, 0x80, 0, dev_desc),
    mon(1, "S", 3, 0x81, -115, b""),
    mon(1, "C", 3, 0x81, 0, bytes(range(18))),
])
