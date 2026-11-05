import sys, struct, os, re, json

def u16(b, o): return struct.unpack_from('<H', b, o)[0]
def u32(b, o): return struct.unpack_from('<I', b, o)[0]
def u64(b, o): return struct.unpack_from('<Q', b, o)[0]

class PE:
    def __init__(self, path):
        self.path = path
        self.d = open(path, 'rb').read()
        d = self.d
        assert d[:2] == b'MZ'
        e = u32(d, 0x3c)
        assert d[e:e+4] == b'PE\0\0'
        coff = e + 4
        self.machine = u16(d, coff)
        self.nsec = u16(d, coff + 2)
        self.ts = u32(d, coff + 4)
        self.opt_size = u16(d, coff + 16)
        self.chars = u16(d, coff + 18)
        opt = coff + 20
        self.magic = u16(d, opt)
        self.is64 = self.magic == 0x20b
        self.entry = u32(d, opt + 16)
        self.imagebase = u64(d, opt + 24) if self.is64 else u32(d, opt + 28)
        self.subsystem = u16(d, opt + 68)
        self.dllchars = u16(d, opt + 70)
        dd = opt + (112 if self.is64 else 96)
        self.ddirs = []
        for i in range(16):
            self.ddirs.append((u32(d, dd + i*8), u32(d, dd + i*8 + 4)))
        self.secs = []
        so = opt + self.opt_size
        for i in range(self.nsec):
            o = so + i*40
            name = d[o:o+8].rstrip(b'\0').decode('latin1')
            vsize = u32(d, o+8); vaddr = u32(d, o+12)
            rsize = u32(d, o+16); raddr = u32(d, o+20)
            ch = u32(d, o+36)
            self.secs.append(dict(name=name, vsize=vsize, vaddr=vaddr, rsize=rsize, raddr=raddr, chars=ch))

    def off(self, rva):
        for s in self.secs:
            if s['vaddr'] <= rva < s['vaddr'] + max(s['vsize'], s['rsize']):
                return s['raddr'] + (rva - s['vaddr'])
        return None

    def cstr(self, rva, maxlen=512):
        o = self.off(rva)
        if o is None: return None
        end = self.d.find(b'\0', o, o + maxlen)
        if end < 0: end = o + maxlen
        return self.d[o:end].decode('latin1')

    def imports(self):
        out = []
        rva, size = self.ddirs[1]
        if not rva: return out
        o = self.off(rva)
        i = 0
        while True:
            ilt = u32(self.d, o + i*20); name_rva = u32(self.d, o + i*20 + 12)
            oft = u32(self.d, o + i*20 + 16)
            if ilt == 0 and name_rva == 0 and oft == 0: break
            dll = self.cstr(name_rva)
            funcs = []
            thunk = oft or ilt
            t = self.off(thunk)
            if t:
                w = 8 if self.is64 else 4
                j = 0
                while True:
                    v = u64(self.d, t + j*w) if self.is64 else u32(self.d, t + j*w)
                    if v == 0: break
                    if v & (1 << (63 if self.is64 else 31)):
                        funcs.append('#%d' % (v & 0xffff))
                    else:
                        s = self.cstr((v & 0x7fffffff) + 2 if False else (v & 0xffffffff) + 2)
                        funcs.append(s)
                    j += 1
                    if j > 5000: break
            out.append((dll, funcs))
            i += 1
            if i > 500: break
        return out

    def exports(self):
        out = []
        rva, size = self.ddirs[0]
        if not rva: return out
        o = self.off(rva)
        nnames = u32(self.d, o + 24)
        names_rva = u32(self.d, o + 32)
        ords_rva = u32(self.d, o + 36)
        no = self.off(names_rva)
        oo = self.off(ords_rva)
        for i in range(nnames):
            nr = u32(self.d, no + i*4)
            name = self.cstr(nr)
            ordi = u16(self.d, oo + i*2) if oo else 0
            out.append((name, ordi))
        return out

def strings(d, minlen=5):
    res = []
    for m in re.finditer(rb'[\x20-\x7e]{%d,}' % minlen, d):
        res.append((m.start(), m.group().decode('latin1')))
    return res

def wstrings(d, minlen=4):
    res = []
    for m in re.finditer(rb'(?:[\x20-\x7e]\x00){%d,}' % minlen, d):
        res.append((m.start(), m.group().decode('utf-16le', 'replace')))
    return res

if __name__ == '__main__':
    for p in sys.argv[1:]:
        pe = PE(p)
        print('=' * 90)
        print(p)
        print('  machine=%04x nsec=%d ts=%d magic=%04x is64=%s imagebase=%x entry=%x subsystem=%d dll=%d' % (
            pe.machine, pe.nsec, pe.ts, pe.magic, pe.is64, pe.imagebase, pe.entry, pe.subsystem, pe.dllchars))
        for s in pe.secs:
            print('  sec %-10s va=%08x vs=%08x ra=%08x rs=%08x ch=%08x' % (s['name'], s['vaddr'], s['vsize'], s['raddr'], s['rsize'], s['chars']))
        imp = pe.imports()
        print('  IMPORTS (%d dlls):' % len(imp))
        for dll, funcs in imp:
            print('    %s (%d)' % (dll, len(funcs)))
        exp = pe.exports()
        if exp:
            print('  EXPORTS (%d):' % len(exp))
            for n, o in exp[:400]:
                print('    %s @%d' % (n, o))
