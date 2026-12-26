"""Copy a SITL log for committing.

usage: strip.py IN OUT   (a .bin / .BIN or a .tlog)
Zeros the board's ID in the text messages: SITL reports /etc/machine-id, which identifies the
computer it ran on. Leaves out a DataFlash log's SIM2 records (SITL-only, loop rate).
"""
import re, sys

# The ID is 32 hex digits on their own. Zeros keep every record's length and form.
ID = re.compile(rb'(?<![0-9A-Za-z])[0-9a-f]{32}(?![0-9A-Za-z])')
STATUSTEXT, STATUSTEXT_CRC_EXTRA = 253, 83


def blank(b):
    return ID.sub(b'0' * 32, b)


def dataflash(d):
    out = bytearray(); L = {128: 89}; N = {}; i = 0
    while i + 3 <= len(d):
        if d[i] != 0xA3 or d[i+1] != 0x95 or d[i+2] not in L:
            out.append(d[i]); i += 1; continue
        t = d[i+2]
        if t == 128:
            L[d[i+3]] = d[i+4]; N[d[i+3]] = d[i+5:i+9].rstrip(b'\0')
        rec = d[i:i+L[t]]
        if N.get(t) == b'MSG':
            rec = blank(rec)
        if N.get(t) != b'SIM2':
            out += rec
        i += L[t]
    return out + d[i:]


def crc(b):
    """MAVLink's checksum (CRC-16/MCRF4XX)."""
    c = 0xFFFF
    for x in b:
        x ^= c & 0xFF
        x = (x ^ (x << 4)) & 0xFF
        c = (c >> 8) ^ (x << 8) ^ (x << 3) ^ (x >> 4)
    return c.to_bytes(2, 'little')


def tlog(d):
    """Each frame follows its 8-byte time. A changed one gets a new checksum."""
    out = bytearray(d); i = 8
    while i + 12 <= len(d):
        n = d[i+1]
        if d[i] == 0xFD:
            head, msgid, end = 10, int.from_bytes(d[i+7:i+10], 'little'), i + 12 + n + (13 if d[i+2] & 1 else 0)
        elif d[i] == 0xFE:
            head, msgid, end = 6, d[i+5], i + 8 + n
        else:
            i += 1; continue
        if msgid == STATUSTEXT:
            body = d[i+1:i+head+n]; new = blank(body)
            if new != body:
                extra = bytes([STATUSTEXT_CRC_EXTRA])
                assert crc(body + extra) == d[i+head+n:i+head+n+2], "not a STATUSTEXT frame"
                assert d[i] == 0xFE or not d[i+2] & 1, "a signed frame can't be changed"
                out[i+1:i+head+n+2] = new + crc(new + extra)
        i = end + 8
    return out


src = open(sys.argv[1], 'rb').read()
open(sys.argv[2], 'wb').write(tlog(src) if sys.argv[1].endswith('.tlog') else dataflash(src))
