import struct, sys, zlib
d=open(sys.argv[1],'rb').read()
h=struct.unpack('>25I',d[:100])
hs,ver,fmt,depth,w,hgt=h[0],h[1],h[2],h[3],h[4],h[5]
bpl=h[12]; ncolors=h[19]
off=hs+ncolors*12
rows=[]
for y in range(hgt):
    r=d[off+y*bpl:off+y*bpl+w*4]
    px=bytearray()
    for x in range(w):
        b,g,rr=r[x*4],r[x*4+1],r[x*4+2]
        px+=bytes((rr,g,b))
    rows.append(b'\0'+bytes(px))
raw=b''.join(rows)
def chunk(t,c): return struct.pack('>I',len(c))+t+c+struct.pack('>I',zlib.crc32(t+c)&0xffffffff)
png=b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',w,hgt,8,2,0,0,0))+chunk(b'IDAT',zlib.compress(raw,6))+chunk(b'IEND',b'')
open(sys.argv[2],'wb').write(png); print(w,hgt)
