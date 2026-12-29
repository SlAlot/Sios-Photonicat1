"""Offline checks for the optional full Photonicat client stack."""
import sys, subprocess, re, os
os.environ["LC_ALL"]="C"
from pathlib import Path
root=Path(sys.argv[1]).resolve(strict=True)
def symbols(path):
    rows=subprocess.check_output(['readelf','-DsW',path],text=True)
    return [r.split() for r in rows.splitlines() if re.match(r'^\s*\d+:',r) and len(r.split())>=8]
def check(path):
    seen=set()
    def visit(p):
        if p in seen:return
        seen.add(p)
        if not p.resolve().is_relative_to(root):raise ValueError(p)
        deps=subprocess.check_output(['readelf','-dW',p],text=True)
        for lib in re.findall(r'NEEDED.*?\[(.*?)\]',deps):
            visit(next(q for q in (root/'lib'/lib,root/'usr/lib'/lib) if q.is_file()))
    visit(path)
    if path.suffix=='.so':
        visit(root/'usr/bin/ucode')
    defined={r[7] for p in seen for r in symbols(p) if r[6]!='UND'}
    rows=symbols(path)
    missing={r[7] for r in rows if r[6]=='UND' and r[4]=='GLOBAL'}-defined
    if not rows or missing:raise ValueError((path,missing))
    print('PASS',path.name,len(rows))
for name in ['usr/sbin/udhcpsnoop','usr/sbin/umdns','usr/lib/ucode/uht.so','usr/lib/ucode/struct.so','usr/bin/ping']:
    check(root/name)
