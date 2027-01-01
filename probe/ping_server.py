"""Keeps a client in the login state and measures round trips with login plugin requests.
   ping_server.py PORT SECONDS  (no proof of the account is asked)"""
import socket, struct, sys, time, statistics
port, seconds = int(sys.argv[1]), float(sys.argv[2])
def vi(n):
    o=b""
    while True:
        o+=bytes([(n&0x7f)|(0x80 if n>0x7f else 0)]); n>>=7
        if not n: return o
s=socket.create_server(("0.0.0.0",port)); c,_=s.accept(); c.setsockopt(6,1,1); f=c.makefile("rb")
def rv(r):
    n=i=0
    while True:
        b=r(1)[0]; n|=(b&0x7f)<<i; i+=7
        if not b&0x80: return n
def recv():
    d=f.read(rv(f.read)); p=[0]
    def r(n):
        p[0]+=n; return d[p[0]-n:p[0]]
    return r, rv(r)
r,_=recv(); print("protocol", rv(r), flush=True); recv()
took=[]; n=0; begun=time.time(); last=begun
while time.time()-begun<seconds:
    n+=1; ch=b"probe:ping"; d=b"\x04"+vi(n)+vi(len(ch))+ch
    t=time.perf_counter(); c.sendall(vi(len(d))+d)
    while True:
        r,i=recv()
        if i==2 and rv(r)==n: break
    took.append((time.perf_counter()-t)*1000)
    time.sleep(0.05+(n%7)/1000)
took.sort(); q=lambda p:took[min(len(took)-1,int(len(took)*p))]
print(f"RTT n={len(took)} 50%={q(.5):.2f} 90%={q(.9):.2f} 99%={q(.99):.2f} max={took[-1]:.2f} mean={statistics.mean(took):.2f} ms", flush=True)
