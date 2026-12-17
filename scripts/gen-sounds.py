# Synthesizes Nex's notification chimes: soft bell tones (sine + a few
# inharmonic partials, fast attack, exponential decay), mono 16-bit 32 kHz.
import math, struct, wave, sys, os
SR = 32000
def bell(freq, dur, amp=1.0, decay=4.0, partials=((1,1.0),(2.0,0.32),(3.01,0.12),(4.2,0.05))):
    n = int(SR*dur); out=[0.0]*n
    for i in range(n):
        t=i/SR
        env = min(1.0, t/0.004) * math.exp(-decay*t)
        v=0.0
        for m,a in partials:
            v += a*math.exp(-decay*(m-1)*0.6*t)*math.sin(2*math.pi*freq*m*t)
        out[i]=amp*env*v
    return out
def mix(parts, total):
    n=int(SR*total); buf=[0.0]*n
    for start, samples in parts:
        s=int(SR*start)
        for i,v in enumerate(samples):
            if s+i<n: buf[s+i]+=v
    peak=max(abs(x) for x in buf) or 1
    return [x/peak*0.7 for x in buf]
def note(name):
    idx={'C':-9,'D':-7,'E':-5,'F':-4,'G':-2,'A':0,'B':2}
    n=name[0]; acc=0; rest=name[1:]
    if rest[0]=='#': acc=1; rest=rest[1:]
    if rest[0]=='b': acc=-1; rest=rest[1:]
    o=int(rest); semis=idx[n]+acc+(o-4)*12
    return 440*2**(semis/12)
S={
 'success':   mix([(0,bell(note('E5'),1.0,decay=5)),(0.11,bell(note('B5'),1.1,decay=4))],1.2),
 'attention': mix([(0,bell(note('G5'),0.9,decay=5,amp=.8)),(0.12,bell(note('C6'),0.9,decay=5,amp=.8)),(0.24,bell(note('E6'),1.1,decay=4))],1.35),
 'error':     mix([(0,bell(note('E5'),0.9,decay=5)),(0.14,bell(note('C5'),1.1,decay=4))],1.25),
 'warning':   mix([(0,bell(note('A5'),0.6,decay=7)),(0.16,bell(note('A5'),0.9,decay=5))],1.05),
 'ready':     mix([(0,bell(note('C6'),1.0,decay=4.5))],1.0),
 'loading':   mix([(0,bell(note('D5'),0.5,decay=9,amp=.6))],0.5),
 'tap':       mix([(0,bell(note('A6'),0.15,decay=30,partials=((1,1.0),(2.0,0.2))))],0.15),
}
dst=sys.argv[1]; os.makedirs(dst,exist_ok=True)
for k,v in S.items():
    w=wave.open(os.path.join(dst,k+'.wav'),'wb'); w.setnchannels(1); w.setsampwidth(2); w.setframerate(SR)
    w.writeframes(b''.join(struct.pack('<h',int(max(-1,min(1,x))*32767)) for x in v)); w.close()
