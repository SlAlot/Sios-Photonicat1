const encoder = new TextEncoder();
const controls = /[\u0000-\u001f\u007f-\u009f]/u;
export function wifiInputErrors({ssid,key,security,previousSecurity}) {
  return {
    ssid:!ssid || encoder.encode(ssid).length > 32 || controls.test(ssid)
      ? '名称最多 32 字节；中文通常每字占 3 字节，不能包含控制字符。' : '',
    key:!['none','owe'].includes(security) && (key
      ? encoder.encode(key).length < 8 || encoder.encode(key).length > 63 || controls.test(key)
      : security !== previousSecurity)
      ? '此加密方式需要 8 至 63 字节的密码；中文通常每字占 3 字节。' : ''
  };
}
