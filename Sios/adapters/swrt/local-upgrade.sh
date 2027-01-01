attach_image_id() {
    jq -e --slurpfile meta "$DIR/sios-meta" '
        del(.imageId) | $meta[0].imageId as $id |
        if ($id | type) == "string" and ($id | test("^[0-9a-f]{64}$"))
        then .imageId=$id else . end' "$RELEASE" > "$DIR/id.new" || fail '固件元数据无效'
    mv "$DIR/id.new" "$RELEASE"
}
# Sourced by swrt-upgrade, under the same lock and with the same final
# sysupgrade checks as an online release. Uploading never installs an image.
check_local() {
    case "$FS" in ext4|squashfs) ;; *) fail '未知文件系统';; esac
    fwtool -i "$DIR/local-meta" "$IMAGE" || fail '缺少固件元数据'
    jq -e --arg board "$BOARD" '.supported_devices == [$board] and .version.target == "rockchip/armv8"' "$DIR/local-meta" >/dev/null || fail '固件机型不符'
    # Match the root partition at 64 MiB, including its filesystem magic.
    case "$FS" in
        ext4) skip=67109944; count=2; expected_magic=53ef;;
        squashfs) skip=67108864; count=4; expected_magic=68737173;;
    esac
    magic=$(gzip -dc "$IMAGE" 2>/dev/null | dd bs=65536 skip="$skip" count="$count" iflag=skip_bytes,count_bytes,fullblock status=none | hexdump -v -e '1/1 "%02x"')
    [ "$magic" = "$expected_magic" ] || fail '固件与当前文件系统不匹配'
}
case "$MODE" in
    stage-local|discard-local)
        lock
        require_device
        case "$(jq -r .phase "$STATE" 2>/dev/null || true)" in
            installing|preparing) reply_error '正在安装固件'; exit 1 ;;
        esac
        if [ "$MODE" = discard-local ]; then
            jq -e '.local == true' "$RELEASE" >/dev/null || exit 1
            rm -f "$RELEASE" "$IMAGE" "$DIR/local-meta"
            phase idle '本地固件已移除'
            emit_status
            exit
        fi
        case "$2" in ''|*[!0-9]*) exit 1;; esac
        [ "$2" -ge 1048576 ] && [ "$2" -le 402653184 ] || exit 1
        free=$(df -k "$DIR" | awk 'END{print $4}')
        [ "$free" -gt $(( $2 / 1024 + 65536 )) ] || { reply_error '内存盘空间不足'; exit 1; }
        trap worker_exit EXIT
        phase verifying '正在核对本地固件'
        rm -f "$RELEASE" "$IMAGE.part" "$IMAGE"
        head -c "$2" >"$IMAGE.part"
        [ "$(stat -c %s "$IMAGE.part")" = "$2" ] || fail '上传不完整'
        mv "$IMAGE.part" "$IMAGE"
        digest=$(sha256sum "$IMAGE")
        jq -nc --arg sha "${digest%% *}" --argjson bytes "$2" '{local:true,size:$bytes,sha256:$sha,name:"sysupgrade.img.gz"}' > "$DIR/release.new"
        mv "$DIR/release.new" "$RELEASE"
        check_image
        phase ready '兼容性检查已通过，请核对 SHA256 及文件来源后再安装'
        emit_status
        exit
        ;;
esac
