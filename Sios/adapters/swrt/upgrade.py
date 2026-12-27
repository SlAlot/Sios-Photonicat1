"""Extend the pinned board's upgrade script without changing online checks."""
from pathlib import Path
def adapt(text):
    old=r'[1-9][0-9]*\\.[0-9]$'
    assert text.count(old)==3
    text=text.replace(old,r'[1-9][0-9]*\\.[0-9]+\\.[0-9]+$')
    text=text.replace('SlAlot/ImmortalWrt_Photonicat1','SlAlot/Sios-Photonicat1')
    text=text.replace('("immortalwrt-photonicat-1-" + $fs + "-sysupgrade-" + $version + ".img.gz")','("Sios-" + $version + "-Photonicat1-" + $fs + "-sysupgrade.img.gz")')
    text=text.replace('immortalwrt-photonicat-1-$FS-sysupgrade-$version.img.gz','Sios-$version-Photonicat1-$FS-sysupgrade.img.gz')
    assert 'immortalwrt-photonicat-1-' not in text
    i=text.index('    require_source', text.index('check_image()'))
    j=text.index('    expected=',i)
    insert="""    if jq -e '.local == true' "$RELEASE" >/dev/null; then
        check_local
    else
"""
    text=text[:i]+insert+text[i:j]+'    fi\n'+text[j:]
    i=text.index('case "$MODE" in')
    return text[:i]+Path(__file__).with_name('local-upgrade.sh').read_text()+'\n'+text[i:]
