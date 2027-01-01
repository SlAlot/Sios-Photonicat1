"""Extend the pinned board's upgrade script with bounded HTTPS fallback."""
from pathlib import Path
def adapt(text):
    old=r'[1-9][0-9]*\\.[0-9]$'
    assert text.count(old)==3
    text=text.replace(old,r'[1-9][0-9]*\\.[0-9]+\\.[0-9]+$')
    text=text.replace('SlAlot/ImmortalWrt_Photonicat1','SlAlot/Sios-Photonicat1')
    text=text.replace('("immortalwrt-photonicat-1-" + $fs + "-sysupgrade-" + $version + ".img.gz")','("Sios-" + $version + "-Photonicat1-" + $fs + "-sysupgrade.img.gz")')
    text=text.replace('immortalwrt-photonicat-1-$FS-sysupgrade-$version.img.gz','Sios-$version-Photonicat1-$FS-sysupgrade.img.gz')
    assert 'immortalwrt-photonicat-1-' not in text
    # Never trust both API and checksum from the mirror. GitHub API and
    # release assets can fail independently. Only retry transport failures.
    text=text.replace('$image.size <= 1073741824','$image.size <= 402653184')
    begin=text.index('fetch() {')
    end=text.index('transport_url() {',begin)
    direct=text[begin:end].replace('fetch() {','fetch_once() {').replace('$(transport_url "$1")','$1').replace('--max-time 15','--max-time 8')
    if direct.count('-o "$2" "$1"')!=1: raise ValueError("unexpected release fetch")
    policy="""fetch() {
    if fetch_once "$1" "$2"; then
        api_trusted=1
        return 0
    fi
    [ "$SOURCE" = proxy ] || return 1
    case "$1" in
        "$API/latest"|"$API/tags/"*) api_trusted=0 ;;
        *)
            [ "${api_trusted:-0}" = 1 ] &&
                jq -e '.digest | strings | test("^sha256:[0-9a-f]{64}$")' "$DIR/release.new" >/dev/null || return 1
            ;;
    esac
    rm -f "$2" && fetch_once "$(transport_url "$1")" "$2"
}
"""
    text=text[:begin]+direct+policy+text[end:]
    # SHA256 URL must come from the freshly validated tag and repository.
    key="""'.checksum_url' """
    if text.count(key+'"$RELEASE"')!=1: raise ValueError("unexpected checksum source")
    text=text.replace(key+'"$RELEASE"',key+'"$DIR/release.new"')
    start=text.index('        curl --fail', text.index('        rm -f "$IMAGE" "$IMAGE.part"\n        curl'))
    end=text.index(" || fail ",start)
    curl=text[start:end]
    url="""$(transport_url "$(jq -r '.url' "$RELEASE")")"""
    if curl.count(url)!=1 or '--max-filesize "$size"' not in curl:
        raise ValueError("unexpected image download")
    helper='fetch_image() {\n'+curl.replace(url,'$1')+'\n}\n'
    download="""        asset_url=$(jq -r '.url' "$RELEASE")
        fetch_image "$(transport_url "$asset_url")" || {
            [ "$SOURCE" = proxy ] && rm -f "$IMAGE.part" && fetch_image "$asset_url"
        }"""
    text=(text[:start]+download+text[end:]).replace('transport_url() {',helper+'transport_url() {')
    i=text.index('    require_source', text.index('check_image()'))
    j=text.index('    expected=',i)
    insert="""    if jq -e '.local == true' "$RELEASE" >/dev/null; then
        check_local
    else
"""
    text=text[:i]+insert+text[i:j]+'    fi\n'+text[j:]
    # Only attach a target ID after the original SHA and platform checks.
    marker='    if [ "${KEEP:-0}" = 1 ]; then'
    at=text.index(marker,text.index("check_image() {"))
    text=text[:at]+"""    fwtool -i "$DIR/sios-meta" "$IMAGE" || fail '无法读取镜像标识'
    attach_image_id
""" + text[at:]
    text=text.replace('    jq -nc --arg current "$CURRENT"', """    current_id=$(jq -er '.imageId | strings | select(test("^[0-9a-f]{64}$"))' "$IDENTITY" 2>/dev/null || true)
    jq -nc --arg imageId "$current_id" --arg current "$CURRENT" """.rstrip(),1)
    text=text.replace('{ok:true,current:$current,','{ok:true,imageId:(if $imageId=="" then null else $imageId end),current:$current,',1)
    if 'imageId:(if $imageId' not in text or '--arg imageId' not in text:
        raise ValueError('Unknown OTA status format')
    i=text.index('case "$MODE" in')
    return text[:i]+Path(__file__).with_name('local-upgrade.sh').read_text()+'\n'+text[i:]
