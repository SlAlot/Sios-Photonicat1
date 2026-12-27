// UI conversion only; the Rust service remains the final validator.
export function ipv4Number(value){
  if(!/^\d{1,3}(\.\d{1,3}){3}$/.test(value))return null;
  const parts=value.split('.');if(parts.some(n=>Number(n)>255||String(Number(n))!==n))return null;
  return parts.reduce((n,part)=>n*256+Number(part),0);
}
export function ipv4Address(value){return [24,16,8,0].map(shift=>(value>>>shift)&255).join('.');}
export function subnet(ip,mask){
  const address=ipv4Number(ip),bits=ipv4Number(mask);if(address==null||bits==null)throw Error('请填写有效的 IPv4 地址与子网掩码。');
  const inverse=(~bits)>>>0;if(bits===0||inverse<3||((inverse+1)&inverse)!==0)throw Error('请填写连续且前缀为 1 至 30 的子网掩码。');
  const network=(address&bits)>>>0,broadcast=((address&bits)|inverse)>>>0,first=address>>>24;
  if(first===0||first===127||first>=224||address===network||address===broadcast)throw Error('LAN 地址必须是子网内可用的单播主机地址。');
  return {address,network,broadcast};
}
export function poolAddresses(data){
  try{const {network,broadcast}=subnet(data.ipaddr,data.netmask),start=Number(data.start),limit=Number(data.limit);
    if(!Number.isInteger(start)||!Number.isInteger(limit)||start<1||limit<1||network+start+limit-1>=broadcast)throw Error('无效地址池');
    return {first:ipv4Address(network+start),last:ipv4Address(network+start+limit-1)};}
  catch{return {first:'',last:''};}
}
export function poolOffsets(ip,mask,first,last){
  const {address,network,broadcast}=subnet(ip,mask),a=ipv4Number(first),b=ipv4Number(last);
  if(a==null||b==null||a>b||a<=network||b>=broadcast)throw Error('地址池起止 IP 必须在当前 LAN 子网内，且不能使用网络或广播地址。');
  if(a<=address&&b>=address)throw Error('DHCP 地址池不能包含路由器的 LAN 地址。');
  return {start:a-network,limit:b-a+1};
}
