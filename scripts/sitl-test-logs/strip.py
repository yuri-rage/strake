"""Copy a DataFlash log without the simulator's own SIM2 records (SITL-only, loop rate)."""
import sys
d = open(sys.argv[1], 'rb').read(); out = bytearray(); L = {128: 89}; N = {}; i = 0
while i + 3 <= len(d):
    if d[i] != 0xA3 or d[i+1] != 0x95 or d[i+2] not in L:
        out.append(d[i]); i += 1; continue
    t = d[i+2]
    if t == 128:
        L[d[i+3]] = d[i+4]; N[d[i+3]] = d[i+5:i+9].rstrip(b'\0')
    if N.get(t) not in (b'SIM2',):
        out += d[i:i+L[t]]
    i += L[t]
open(sys.argv[2], 'wb').write(out)
