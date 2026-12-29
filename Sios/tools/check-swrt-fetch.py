"""Offline fallback tests against a supplied original SWRT script. No download."""
import subprocess,sys,tempfile
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'adapters/swrt'))
from upgrade import adapt
text=adapt((Path(sys.argv[1])/'usr/libexec/swrt-upgrade').read_text())
subprocess.run(['sh','-n'],input=text,text=True,check=True)
assert '.size <= 402653184' in text
assert """'.checksum_url' "$DIR/release.new" """ .strip() in text
assert 'GitHub 附件摘要与校验清单不一致' in text
functions=text[text.index('fetch_once()'):text.index('require_source()')]
with tempfile.TemporaryDirectory() as tmp:
    subprocess.run(['sh','-eu'],cwd=tmp,input=functions+'''
DIR=.
API=https://api.github.com/repos/test/releases
SOURCE=proxy
fetch_once(){
    case "$1" in
        https://gh-proxy.com/*) echo mirror > "$2";;
        */latest|*/tags/*) [ "$online" = 1 ] && echo direct > "$2";;
        *) [ "$asset" = 1 ] && echo direct > "$2";;
    esac
}
online=0 asset=0
fetch "$API/latest" index
test "$(cat index)" = mirror
fetch "$API/tags/v1.2.3" index
if fetch https://github.com/test/sums sums; then exit 2; fi
asset=1
fetch https://github.com/test/sums sums
test "$(cat sums)" = direct
online=1 asset=0
fetch "$API/tags/v1.2.3" index
echo '{}' > release.new
if fetch https://github.com/test/sums sums; then exit 3; fi
jq -nc '{digest:("sha256:"+("a"*64))}' > release.new
fetch https://github.com/test/sums sums
test "$(cat sums)" = mirror
SOURCE=github online=0
if fetch "$API/latest" index; then exit 4; fi
''',text=True,check=True)
    # Exercise the production image fallback block without sending a request.
    start=text.index('        asset_url=')
    download=text[start:text.rindex('        mv "$IMAGE.part" "$IMAGE"')]
    subprocess.run(['sh','-eu'],cwd=tmp,input=functions+'''
DIR=.
RELEASE=release.json
IMAGE=firmware
size=123
echo '{"url":"https://github.com/test/release"}' > "$RELEASE"
fail(){ exit 10; }
curl(){
    for arg; do
        case "$arg" in
            https://gh-proxy.com/*) echo proxy >> calls; echo partial > "$IMAGE.part"; return 1 ;;
            https://github.com/test/release) test ! -e "$IMAGE.part" || exit 11; echo direct >> calls; return 0 ;;
        esac
    done
    exit 12
}
SOURCE=proxy
'''+download+'''
test "$(cat calls)" = "proxy
direct"
: > calls
SOURCE=github
'''+download+'''
test "$(cat calls)" = direct
''',text=True,check=True)
print('PASS original upgrade adapter, split-trust fallback, partial cleanup and direct-only policy')
