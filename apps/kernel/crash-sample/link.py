#!/usr/bin/env python3
"""A linker for the small programs that show and test Kernel's page about crashes, for computers without one for Arm.

python3 -I link.py OUT.elf IN.o ADDRESS [BUILD_ID]
make.sh beside this file makes all of them.

It takes one compiled file, puts its parts behind each other from ADDRESS on (RAM from 0x20000000), fills in the
addresses, and writes an ELF program. Only the kinds of references that clang makes for these files are known, any
other stops it. llvm-objdump, llvm-symbolizer and llvm-dwarfdump read what it writes.
"""
import struct
import sys


def main():
    out, obj, base = sys.argv[1], open(sys.argv[2], "rb").read(), int(sys.argv[3], 0)
    build_id = bytes.fromhex(sys.argv[4]) if len(sys.argv) > 4 else b""
    u32 = lambda b, at: struct.unpack_from("<I", b, at)[0]
    at, count, names = u32(obj, 32), *struct.unpack_from("<HH", obj, 48)
    head = [list(struct.unpack_from("<10I", obj, at + 40 * i)) for i in range(count)]
    data = [bytearray(obj[h[4] : h[4] + h[5]]) if h[1] != 8 else bytearray() for h in head]
    text = lambda table, i: bytes(data[table][i : data[table].index(0, i)]).decode()
    name = [text(names, h[0]) for h in head]

    # What a linker throws out: the code is gone, and its debug information stays, as if it lay at address 0.
    for h, n in zip(head, name):
        if n.startswith(".text.gone"):
            h[2] = 0
    flash, ram = base, 0x20000000
    for want in (lambda h: not h[2] & 1, lambda h: h[2] & 1):  # code and constants, then what is written to
        for h in sorted(head, key=lambda h: text(names, h[0]) != ".vectors"):
            if h[2] & 2 and want(h):
                where = ram if h[2] & 1 else flash
                where = -(-where // max(1, h[8])) * max(1, h[8])
                h[3] = where
                if h[2] & 1:
                    ram = where + h[5]
                else:
                    flash = where + h[5]

    table = next(i for i, h in enumerate(head) if h[1] == 2)
    symbols = [list(struct.unpack_from("<IIIBBH", data[table], 16 * i)) for i in range(head[table][5] // 16)]
    value = lambda s: s[1] + (head[s[5]][3] if 0 < s[5] < 0xFF00 else 0)
    for h, content in zip(head, data):
        if h[1] != 9:  # REL: the number to add stands at the place itself
            continue
        to, place = data[h[7]], head[h[7]][3]
        for i in range(0, len(content), 8):
            off, info = struct.unpack_from("<II", content, i)
            s, kind = symbols[info >> 8], info & 0xFF
            assert s[5] or s[0] == 0, f"{text(head[table][6], s[0])} is not in this file"
            target, p = value(s), place + off
            if kind == 2:  # R_ARM_ABS32
                thumb = 1 if s[3] & 15 == 2 and not s[1] & 1 else 0
                struct.pack_into("<I", to, off, (u32(to, off) + target | thumb) & 0xFFFFFFFF)
            elif kind == 3:  # R_ARM_REL32
                struct.pack_into("<I", to, off, (u32(to, off) + target - p) & 0xFFFFFFFF)
            elif kind == 42:  # R_ARM_PREL31
                old = u32(to, off)
                struct.pack_into("<I", to, off, old & 1 << 31 | (old + target - p) & 0x7FFFFFFF)
            elif kind in (10, 30):  # R_ARM_THM_CALL, R_ARM_THM_JUMP24
                a, b = struct.unpack_from("<HH", to, off)
                n = (target & ~1) - p - 4
                sign, i1, i2 = n >> 24 & 1, n >> 23 & 1, n >> 22 & 1
                a = a & 0xF800 | sign << 10 | n >> 12 & 0x3FF
                b = b & 0xD000 | (1 ^ i1 ^ sign) << 13 | (1 ^ i2 ^ sign) << 11 | n >> 1 & 0x7FF
                struct.pack_into("<HH", to, off, a, b)
            elif kind in (47, 48):  # R_ARM_THM_MOVW_ABS_NC, R_ARM_THM_MOVT_ABS
                a, b = struct.unpack_from("<HH", to, off)
                n = target + ((a & 15) << 12 | (a >> 10 & 1) << 11 | (b >> 12 & 7) << 8 | b & 255)
                n = n >> 16 if kind == 48 else n
                a = a & 0xFBF0 | n >> 12 & 15 | (n >> 11 & 1) << 10
                struct.pack_into("<HH", to, off, a, b & 0x8F00 | (n >> 8 & 7) << 12 | n & 255)
            else:
                raise SystemExit(f"a reference of kind {kind} is not known here")

    for i, s in enumerate(symbols):
        struct.pack_into("<I", data[table], 16 * i + 4, value(s))
    keep = [i for i, h in enumerate(head) if h[1] not in (9, 0x70000001) and not name[i].startswith((".ARM.ex", ".rel", ".llvm", ".text.gone"))]
    new = {old: i for i, old in enumerate(keep)}
    for i, s in enumerate(symbols):
        if 0 < s[5] < 0xFF00 and s[5] in new:
            struct.pack_into("<H", data[table], 16 * i + 14, new[s[5]])
        elif 0 < s[5] < 0xFF00:
            data[table][16 * i : 16 * i + 16] = bytes(16)
    if build_id:
        keep.append(len(head))
        head.append([len(data[names]), 7, 0, 0, 0, 0, 0, 0, 4, 0])
        data[names] += b".note.gnu.build-id\0"
        data.append(bytearray(struct.pack("<III", 4, len(build_id), 3) + b"GNU\0" + build_id))

    body, rows = bytearray(52), b""
    for old in keep:
        h = head[old]
        size = h[5] if h[1] == 8 else len(data[old])
        body += bytes(-len(body) % 4)
        rows += struct.pack("<10I", h[0], h[1], h[2], h[3], len(body), size, new.get(h[6], 0) if h[1] == 2 else 0, h[7], h[8], h[9])
        body += data[old]
    body += bytes(-len(body) % 4)
    entry = next((value(s) for s in symbols if text(head[table][6], s[0]) == "Reset_Handler"), 0)
    body[:52] = obj[:16] + struct.pack("<HHIIIIIHHHHHH", 2, 40, 1, entry, 0, len(body), 0x05000200, 52, 32, 0, 40, len(keep), new[names])
    open(out, "wb").write(body + rows)


if __name__ == "__main__":
    main()
