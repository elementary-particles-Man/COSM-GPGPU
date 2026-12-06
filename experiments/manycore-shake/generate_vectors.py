#!/usr/bin/env python3
"""Public synthetic SHAKE vectors; fixture contains no private data."""
import argparse, hashlib
p=argparse.ArgumentParser()
p.add_argument("--counts",default="1,4,16,64,256")
p.add_argument("--quick",action="store_true")
a=p.parse_args()
for rate, fn in [(168,hashlib.shake_128),(136,hashlib.shake_256)]:
    shapes=[(0,32),(1,1),(rate-1,rate+1),(rate,rate),(rate+1,rate*2+3),(673,640),(2081,2048)]
    for n,m in shapes:
        for count in ([1] if a.quick else map(int,a.counts.split(","))):
            if count<1 or 4+count*((n+3)//4+(m+3)//4)>1048576:
                continue
            print(rate,n,m,count)
            for i in range(count):
                data=bytes((j*131+i*17+(j>>8))&255 for j in range(n))
                print(data.hex() or "-",fn(data).hexdigest(m))
