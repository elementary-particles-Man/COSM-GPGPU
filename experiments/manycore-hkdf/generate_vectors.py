#!/usr/bin/env python3
"""Generate public HKDF-SHA256 fixtures (IKM || info, default zero salt)."""
import argparse,hmac
def hkdf(ikm,info,n):
    prk=hmac.digest(bytes(32),ikm,"sha256")
    prev=b"";out=bytearray()
    for ctr in range(1,(n+31)//32+1):
        prev=hmac.digest(prk,prev+info+bytes([ctr]),"sha256")
        out.extend(prev)
    return bytes(out[:n])
def main():
    p=argparse.ArgumentParser()
    p.add_argument("--quick",action="store_true")
    p.add_argument("--counts",default="1,32,256,1024")
    a=p.parse_args()
    shapes=[(0,1),(1,32),(22,33),(23,640),(24,2048),(55,31),(56,33),(64,640),(64,2048)]
    for d in (32,64):
        for info_n,out_n in shapes:
            for count in ([1] if a.quick else map(int,a.counts.split(","))):
                if count<1 or 4+count*((d+info_n+3)//4+(out_n+3)//4)>1048576:
                    continue
                print(d,d+info_n,out_n,count)
                for i in range(count):
                    ikm=bytes((j*131+i*17+(j>>8))&255 for j in range(d))
                    info=bytes((j*19+i*7+info_n)&255 for j in range(info_n))
                    print((ikm+info).hex(),hkdf(ikm,info,out_n).hex())
if __name__=="__main__":main()
