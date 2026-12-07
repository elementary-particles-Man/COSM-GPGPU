#!/usr/bin/env python3
"""Functional model of subgroup shuffle indexing and split-word rotation.
No GPU/GLSL execution or performance claims."""
import hashlib
import re
from pathlib import Path

MASK=(1<<64)-1
SRC=Path(__file__).with_name("shake_subgroup.comp").read_text()
RHO=[int(x) for x in re.search(r"rho\[25\]=uint\[25\]\((.*?)\);",SRC,re.S)[1].split(",")]
RC=[int(a,0)|(int(b,0)<<32) for a,b in re.findall(r"uvec2\((0x[0-9a-f]+|0)u,(0x[0-9a-f]+|0)u\)",SRC.split("uvec2 rol")[0])]
assert len(RHO)==25 and len(RC)==24
def rol(a,n):
    lo=a&0xffffffff; hi=a>>32
    if n==0:return a
    if n>=32:lo,hi=hi,lo;n-=32
    if n==0:return lo|(hi<<32)
    return ((lo<<n|hi>>(32-n))&0xffffffff)|(((hi<<n|lo>>(32-n))&0xffffffff)<<32)
def permute(a):
    for rc in RC:
        c=[a[x]^a[x+5]^a[x+10]^a[x+15]^a[x+20] for x in range(5)]
        t=[rol(v^c[(i%5+4)%5]^rol(c[(i%5+1)%5],1),RHO[i]) for i,v in enumerate(a)]
        b=[t[(i%5+3*(i//5))%5+5*(i%5)] for i in range(25)]
        a=[b[i]^((~b[(i%5+1)%5+5*(i//5)])&b[(i%5+2)%5+5*(i//5)]) for i in range(25)]
        a[0]^=rc
    return a
def shake(msg,n,rate):
    a=[0]*25
    pad=bytearray(msg)+bytearray([31]);pad.extend(bytes((-len(pad))%rate));pad[-1]^=128
    for off in range(0,len(pad),rate):
        for i in range(rate//8):a[i]^=int.from_bytes(pad[off+8*i:off+8*i+8],"little")
        a=permute(a)
    out=bytearray()
    while len(out)<n:
        out.extend(b"".join(v.to_bytes(8,"little") for v in a[:rate//8]))
        if len(out)<n:a=permute(a)
    return bytes(out[:n])
def main():
    count=0
    for rate,fn in [(168,hashlib.shake_128),(136,hashlib.shake_256)]:
        for n,m in [(0,32),(1,1),(rate-1,rate+1),(rate,rate),(rate+1,rate*2+3),(673,640),(2081,2048)]:
            for seed in range(4):
                data=bytes((j*131+seed*17+(j>>8))&255 for j in range(n))
                assert shake(data,m,rate)==fn(data).digest(m),(rate,n,m,seed)
                count+=1
    print(f"subgroup indexing and rotation model: {count}/{count} PASS")
if __name__=="__main__":main()
