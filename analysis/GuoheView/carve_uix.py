import re, os, sys

EXE = r'D:\Program Files\GuoheView\GuoheView.exe'
OUT = r'F:\Gloamere\code\gloamere-image\analysis\GuoheView\uix'
os.makedirs(OUT, exist_ok=True)
d = open(EXE, 'rb').read()

def carve(start, end_marker):
    i = d.find(start.encode('utf-8'))
    j = d.find(end_marker.encode('utf-8'), i)
    if i < 0 or j < 0:
        return None
    return d[i:j + len(end_marker.encode('utf-8'))].decode('utf-8', 'replace')

# 1) all <window ...> ... </window> blobs
pos = 0
n = 0
while True:
    i = d.find(b'<window ', pos)
    if i < 0:
        break
    j = d.find(b'</window>', i)
    if j < 0:
        break
    blob = d[i:j + 9].decode('utf-8', 'replace')
    m = re.search(r'<window[^>]*title="([^"]*)"', blob)
    title = m.group(1) if m else 'unknown'
    fn = os.path.join(OUT, 'window_%02d_%s.uix' % (n, re.sub(r'[\\/:*?"<>| ]', '_', title)))
    open(fn, 'w', encoding='utf-8').write(blob)
    print('%s  %d bytes' % (fn, len(blob)))
    n += 1
    pos = j + 9

# 2) language pack
i = d.find('# GuoheView 简体中文语言包'.encode('utf-8'))
if i > 0:
    seg = d[i:i + 60000].decode('utf-8', 'replace')
    lines = []
    for ln in seg.split('\n'):
        if ln.startswith('#') or '=' in ln or ln.strip() == '':
            lines.append(ln)
        else:
            break
    open(os.path.join(OUT, 'lang_zh-CN.ini'), 'w', encoding='utf-8').write('\n'.join(lines))
    print('lang lines', len(lines))
