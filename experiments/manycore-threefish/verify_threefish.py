#!/usr/bin/env python3
"""Public Threefish-512 primitive model and zero-vector known answer.
Reference: Skein v1.3 specification, Threefish-512 all-zero test.
No GPU claim; no Mail-specific source/data.
"""
import struct
R=[[46,36,19,37],[33,27,14,42],[17,49,36,39],[44,9,54,56],[39,30,34,24],[13,50,10,17],[25,29,39,43],[8,35,56,22]]
P=[2,1,4,7,6,5,0,3]
M=(1<<64)-1
def encrypt(k,t,b):
    k=list(struct.unpack("<8Q",k));t=list(struct.unpack("<2Q",t));x=list(struct.unpack("<8Q",b))
    parity=0x1bd11bdaa9fc1a22
    for v in k:parity^=v
    k.append(parity);t.append(t[0]^t[1])
    def inject(s):
        for i in range(8):x[i]=(x[i]+k[(s+i)%9])&M
        x[5]=(x[5]+t[s%3])&M;x[6]=(x[6]+t[(s+1)%3])&M;x[7]=(x[7]+s)&M
    inject(0)
    for r in range(72):
        for j,rot in enumerate(R[r%8]):
            i=2*j;x[i]=(x[i]+x[i+1])&M
            v=x[i+1];x[i+1]=(((v<<rot)|(v>>(64-rot)))&M)^x[i]
        x[:]=[x[i] for i in P]
        if r%4==3:inject((r+1)//4)
    return struct.pack("<8Q",*x)
def main():
    expected=bytes.fromhex("b1a2bbc6ef6025bc40eb3822161f36e375d1bb0aee3186fbd19e47c5d479947b7bc2f8586e35f0cff7e7f03084b0b7b1f1ab3961a580a3e97eb41ea14a6d7bbe")
    actual=encrypt(bytes(64),bytes(16),bytes(64))
    assert actual==expected,actual.hex()
    print("Threefish-512 public zero KAT PASS (Python model only)")
if __name__=="__main__":main()
