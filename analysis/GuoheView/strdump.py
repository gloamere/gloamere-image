import sys, re, os

def dump(path, outdir):
    d = open(path, 'rb').read()
    base = os.path.splitext(os.path.basename(path))[0]
    a = []
    for m in re.finditer(rb'[\x20-\x7e]{5,}', d):
        a.append('%08x\t%s' % (m.start(), m.group().decode('latin1')))
    u = []
    for m in re.finditer(rb'(?:[\x20-\x7e]\x00){3,}', d):
        u.append('%08x\t%s' % (m.start(), m.group().decode('utf-16le', 'replace')))
    w = []
    for m in re.finditer(rb'(?:[\x00-\xff][\x4e-\x9f]){2,}', d):
        try:
            s = m.group().decode('utf-16le')
        except Exception:
            continue
        if sum(1 for c in s if '\u4e00' <= c <= '\u9fff') >= 2:
            w.append('%08x\t%s' % (m.start(), s))
    for tag, rows in (('ascii', a), ('utf16', u), ('cjk', w)):
        out = os.path.join(outdir, '%s.%s.txt' % (base, tag))
        open(out, 'w', encoding='utf-8', errors='replace').write('\n'.join(rows))
        print('%s -> %d lines' % (out, len(rows)))

if __name__ == '__main__':
    outdir = sys.argv[1]
    for p in sys.argv[2:]:
        dump(p, outdir)
