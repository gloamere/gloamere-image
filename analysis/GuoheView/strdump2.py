import sys, re, os

CJK = re.compile(r'^(?:[A-Za-z0-9 _\-\.\(\)\[\]:,/#%\+\*&\'"=<>|~\?\!\u3000-\u303f\u4e00-\u9fff\uff00-\uffef\u2000-\u206f]{2,})$')

def dump(path, outdir):
    d = open(path, 'rb').read()
    base = os.path.splitext(os.path.basename(path))[0]
    rows = []
    for m in re.finditer(rb'(?:[\x20-\x7e]|[\xe3-\xe9][\x80-\xbf][\x80-\xbf]|[\xef][\xbc-\xbf][\x80-\xbf]|[\xe2][\x80-\x9f][\x80-\xbf]){2,}', d):
        try:
            s = m.group().decode('utf-8')
        except Exception:
            continue
        n = sum(1 for c in s if '\u4e00' <= c <= '\u9fff')
        if n >= 1 and s.strip():
            rows.append('%08x\t%s' % (m.start(), s))
    out = os.path.join(outdir, '%s.utf8cjk.txt' % base)
    open(out, 'w', encoding='utf-8', errors='replace').write('\n'.join(rows))
    print('%s -> %d lines' % (out, len(rows)))

if __name__ == '__main__':
    outdir = sys.argv[1]
    for p in sys.argv[2:]:
        dump(p, outdir)
