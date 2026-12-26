# Flat-colour painter's preview of a block model: python prev3.py model out.png
import json,sys,math,zlib,struct
m=json.load(open(sys.argv[1])); C={"#base":(66,43,20),"#post":(96,76,49),"#red":(161,39,34),"#white":(233,236,236)}
N=420; img=[[(150,180,210)]*(2*N) for _ in range(N)]; zb=[[-1e9]*(2*N) for _ in range(N)]
def cam(p,ry,rx):
    x,y,z=[c-8 for c in p]; a=math.radians(ry); x,z=x*math.cos(a)+z*math.sin(a),-x*math.sin(a)+z*math.cos(a)
    a=math.radians(rx); return x,y*math.cos(a)-z*math.sin(a),y*math.sin(a)+z*math.cos(a)
sh={"up":1,"down":.5,"north":.8,"south":.8,"east":.62,"west":.62}
for k,(ry,rx) in enumerate(((35,25),(215,-15))):
  for e in m["elements"]:
    (a,b,c),(d,f,g)=e["from"],e["to"]
    Q={"up":[(a,f,c),(d,f,c),(d,f,g),(a,f,g)],"down":[(a,b,c),(d,b,c),(d,b,g),(a,b,g)],"north":[(a,b,c),(d,b,c),(d,f,c),(a,f,c)],"south":[(a,b,g),(d,b,g),(d,f,g),(a,f,g)],"west":[(a,b,c),(a,b,g),(a,f,g),(a,f,c)],"east":[(d,b,c),(d,b,g),(d,f,g),(d,f,c)]}
    for n,t in e["faces"].items():
      q=Q[n];o,u,v=q[0],[q[1][i]-q[0][i] for i in range(3)],[q[3][i]-q[0][i] for i in range(3)]
      col=tuple(int(x*sh[n]) for x in C[t["texture"]]);M=lambda w:max(2,int(sum(abs(x) for x in w)*24))
      for i in range(M(u)):
        for j in range(M(v)):
          X,Y,Z=cam([o[h]+u[h]*(i+.5)/M(u)+v[h]*(j+.5)/M(v) for h in range(3)],ry,rx)
          px,py=int(N*k+N/2+X*17),int(N/2-Y*17)
          if 0<=px<2*N and 0<=py<N and Z>zb[py][px]: zb[py][px]=Z;img[py][px]=col
raw=b"".join(b"\0"+bytes(c for p in r for c in p) for r in img)
ch=lambda t,d:struct.pack(">I",len(d))+t+d+struct.pack(">I",zlib.crc32(t+d))
open(sys.argv[2],"wb").write(b"\x89PNG\r\n\x1a\n"+ch(b"IHDR",struct.pack(">IIBBBBB",2*N,N,8,2,0,0,0))+ch(b"IDAT",zlib.compress(raw))+ch(b"IEND",b""))
