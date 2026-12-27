"""Build open factory LAN APs only. Never migrate credentials from the base image."""
import re

def field(row,key):
    match=re.search(r"(?m)^\s*option "+key+r" '([^'\n]*)'",row)
    return match[1] if match else None

def set_field(row,key,value):
    old=field(row,key)
    if old is None:raise ValueError('missing '+key)
    return row.replace(f"option {key} '{old}'",f"option {key} '{value}'")

def wireless(text):
    rows=re.split('(?m)(?=^config )',text.strip())
    devices=[v for v in rows if v.startswith('config wifi-device ')]
    board,=[v for v in devices if '/mmc_host/' in field(v,'path')]
    pci,=[v for v in devices if '.pcie/' in field(v,'path')]
    ap,=[v for v in rows if field(v,'mode')=='ap' and field(v,'network')=='lan']
    sta,=[v for v in rows if field(v,'mode')=='sta' and field(v,'network')=='wwan']
    assert len(devices)==2 and field(sta,'disabled')=='1'
    assert field(ap,'encryption')=='psk2' and 8<=len(field(ap,'key'))<=63
    assert field(ap,'disabled')=='0' and field(board,'country')==field(pci,'country')=='CN'
    # The optional slot remains disabled until the first boot capability probe.
    def radio(v,band,channel,width):
        for k,x in [('band',band),('channel',channel),('htmode',width),('disabled','1' if v==pci else '0')]:
            v=set_field(v,k,x)
        return v.strip()
    def lan(v,suffix):
        name=v.split("'")[1]
        new=set_field(ap,'device',name)
        new=new.replace(ap.splitlines()[0],f"config wifi-iface 'default_{name}'",1)
        ssid='Sios-Photonicat1'+suffix
        assert 1<=len(ssid.encode())<=32
        new=set_field(new,'encryption','none')
        new,count=re.subn(r'(?m)^[ \t]*option[ \t]+key[ \t]+[^\n]*\n?', '', new)
        assert count==1 and field(new,'key') is None
        return set_field(new,'ssid',ssid).strip()
    return '\n\n'.join([radio(board,'2g','auto','HT20'),radio(pci,'5g','36','HE80'),lan(board,'-2.4G'),lan(pci,'-5G')])+'\n'

def remove_section(text,kind,name):
    pattern=rf"(?ms)^config {kind} '{name}'\n.*?(?=^config |\Z)"
    out,n=re.subn(pattern,'',text)
    assert n==1
    return out
