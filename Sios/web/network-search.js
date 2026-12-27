// Destinations only: opening a result never selects a protocol or edits a draft.
export const networkTasks=[
  ['internet/dns','internet/dns/local','局域网设备名称','network','本地域名 NAS hosts 主机记录 打印机'],
  ['internet/dns','internet/dns/upstream','上游解析服务器','dns-resolver','手动 DNS 自动解析'],
  ['internet/wired','internet/wired/setup','有线上网配置','ethernet-port','PPPoE PPOE 拨号 宽带账号 宽带密码 静态 IP 自动获取 IP 运营商 VLAN'],
  ['internet/firewall','internet/firewall/forwarding','端口转发','network','手动端口映射 IPv4 DNAT 外部端口 目标端口'],
  ['internet/firewall','internet/firewall/upnp','自动端口映射','port-mapping','UPnP 自动映射 端口租约'],
  ['internet/firewall','internet/firewall/input','路由器入站规则','firewall-shield','入站防火墙 允许来源 访问本机'],
  ['internet/ipv6','internet/ipv6/wan','有线前缀请求','ipv6-globe','IPv6 WAN DHCPv6-PD 前缀委派'],
  ['internet/ipv6','internet/ipv6/lan','局域网地址分配','ipv6-globe','IPv6 LAN RA 路由通告 SLAAC DHCPv6']
];
export const searchDestination=path=>networkTasks.some(([,target])=>target===path);
export const normalized=text=>text.normalize('NFKC').toLocaleLowerCase().trim();
export function networkMatches(query,parents){
  const words=normalized(query).split(/\s+/).filter(Boolean);
  if(!words.length)return [];
  return networkTasks.filter(([parent,,title,,aliases])=>{
    if(!parents.has(parent)||normalized(parents.get(parent))===words.join(' '))return false;
    const haystack=normalized(title+' '+aliases).replace(/\s+/g,'');
    return words.every(w=>haystack.includes(w));
  });
}
