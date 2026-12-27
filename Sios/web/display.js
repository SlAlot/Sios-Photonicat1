import {feature} from './features.js';
export function bytes(count) {
  if (count == null || !Number.isFinite(Number(count))) return '—';
  const n = Number(count);
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  const exponent = Math.min(4, Math.max(0, Math.floor(Math.log(n || 1) / Math.log(1024))));
  return (n / 1024 ** exponent).toLocaleString('zh-CN', { maximumFractionDigits: exponent > 1 ? 1 : 0 }) + ' ' + units[exponent];
}

export function uptime(value) {
  if (value == null || !Number.isFinite(Number(value))) return '—';
  const mins = Math.floor(Number(value) / 60);
  const days = Math.floor(mins / 1440);
  const hours = Math.floor(mins % 1440 / 60);
  return [days && days + ' 天', hours && hours + ' 小时', mins % 60 + ' 分钟'].filter(Boolean).join(' ');
}

export function routeName(dev) {
  if (!dev) return '未发现默认路由';
  if (dev === 'cpe') return '蜂窝 PHY';
  if (dev === 'wan' || dev.startsWith('pppoe-wan')) return '有线 WAN';
  if (/^(wwan|rmnet|usb|mhi|ccmni)/.test(dev)) return '蜂窝 · ' + dev;
  return dev;
}

export const integratedProfile=()=>feature('integrated');
export const managementUrl=location=>'http://'+location.hostname+':8080/cgi-bin/luci/';
export const managementName=()=>'LuCI';

export function connectionSummary(routes) {
  const v4 = routes?.status?.ipv4==='unknown'?null:routes?.ipv4;
  const v6 = routes?.status?.ipv6==='unknown'?null:routes?.ipv6;
  if (routes == null) return { title:'状态未知',detail:'未读到路由状态' };
  const known=family=>routes?.status?.[family]==='absent';
  if (!v4 && !v6) return known('ipv4')&&known('ipv6')?{ title:'无默认路由',detail:'IPv4 和 IPv6 均无默认出口' }:{title:'状态未知',detail:'默认出口未能完整读取'};
  if (v4 && v6 && v4 !== v6)
    return {title:'IPv4 / IPv6 分流',detail:'IPv4 '+routeName(v4)+' · IPv6 '+routeName(v6)};
  const dev = v4 || v6;
  const family = v4 && v6 ? 'IPv4 和 IPv6' : v4 ? known('ipv6')?'仅有 IPv4 默认路由':'IPv4 默认路由，IPv6 未确认' : known('ipv4')?'仅有 IPv6 默认路由':'IPv6 默认路由，IPv4 未确认';
  const route = routeName(dev);
  if (route.startsWith('蜂窝 · ')) return {title:'蜂窝网络',detail:family+' · '+dev};
  return {title:route,detail:family};
}


function connectionKind(device, data, id) {
  // A phone in USB tethering mode can have the same kernel device prefix as
  // an internal modem. Prefer an explicit netifd mapping when it is available.
  const connections=Array.isArray(data.wan?.connections)?data.wan.connections:[];
  const owner=id || connections.find(row=>row?.device===device&&['sios_sta','sios_usb'].includes(row.id))?.id;
  if (owner==='sios_sta') return 'repeater';
  if (owner==='sios_usb') return 'usb_tether';
  if (data.wan?.kind==='cellular' && (id==='wan' || id==='wan6' || device===data.wan.device || device===data.wan.l3_device)) return 'cellular';
  if (/^ccmni\d+$/.test(device)) return 'cellular';
  if (id === 'wan' || id === 'wan6' || device === 'wan' || device.startsWith('pppoe-wan') ||
    device === data.wan?.device || device === data.wan?.l3_device) return 'wired';
  if (device === 'cpe' || /^(wwan|rmnet|mhi)/.test(device) ||
    /^usb/.test(device) && data.uplink?.mode === 'usb') return 'cellular';
  return device;
}

export function uplinkSummary(data) {
  if (!data) return '正在读取连接状态…';
  if (data.wan?.access_point) return '有线接入点 · 客户端由上游路由器管理';
  const connections = Array.isArray(data.wan?.connections) ? data.wan.connections : [];
  const usable = connection => connection.up === true && Array.isArray(connection.families) &&
    connection.families.some(family=>family === 'ipv4' || family === 'ipv6') &&
    !['offline','error','disconnected'].includes(connection.health);
  const kinds = new Set();
  for (const connection of connections) {
    if (typeof connection.device === 'string' && connection.device && usable(connection))
      kinds.add(connectionKind(connection.device,data,connection.id));
  }
  for (const family of ['ipv4','ipv6']) {
    const device = data.routes?.[family];
    if (typeof device !== 'string' || !device) continue;
    const known = connections.filter(connection=>connection.device === device && Array.isArray(connection.families) && connection.families.includes(family));
    // An explicit failed health check overrides a default route left in place.
    if (known.length && !known.some(usable)) continue;
    kinds.add(connectionKind(device,data,known[0]?.id));
  }
  const radio = servingRadio(data.radio,data.uplink?.mode);
  const labels = [];
  if (kinds.delete('wired')) labels.push('有线 WAN');
  if (kinds.delete('cellular')) labels.push([radio.operator || '蜂窝网络',radio.tech].filter(Boolean).join(' · '));
  if (kinds.delete('repeater')) labels.push('Wi-Fi 中继');
  if (kinds.delete('usb_tether')) labels.push('USB 共享上网');
  labels.push(...kinds);
  return labels.length ? '当前上联：'+labels.join('；') :
    data.routes == null && data.wan?.connections == null ? '上联状态暂不可用' : '暂无可用上联';
}

// A default route is not an Internet health check. Keep the three signals apart.
export function connectionStatus(data,kind) {
  const connections=Array.isArray(data?.wan?.connections)?data.wan.connections:[];
  const entries=connections.filter(row=>typeof row?.device==='string'&&connectionKind(row.device,data,row.id)===kind);
  const families=Object.entries(data?.routes||{}).filter(([family,device])=>['ipv4','ipv6'].includes(family)&&data.routes.status?.[family]!=='unknown'&&typeof device==='string'&&device&&connectionKind(device,data)===kind).map(([family])=>family==='ipv4'?'IPv4':'IPv6');
  const up=entries.some(row=>row.up===true);
  const online=entries.some(row=>row.up===true&&row.health==='online');
  const failed=entries.length>0&&entries.every(row=>row.up===false||['offline','error','disconnected'].includes(row.health));
  const known=entries.length>0;
  if(kind==='wired'&&data?.uplink?.role==='lan')
    return {state:'lan',label:'已设置 LAN',families:[],health:'局域网模式'};
  if(kind==='wired'&&data?.uplink?.carrier===false)
    return {state:'unplugged',label:'未接网线',families:[],health:'等待网线接入'};
  const state=failed?'down':online?'online':up||families.length?'connected':kind==='cellular'&&servingRadio(data?.radio).cell?'registered':'unknown';
  const labels={down:'未连接',online:'互联网可达',connected:'已连接',registered:'已注册网络',unknown:'状态未知'};
  return {state,label:labels[state],families,health:online?'健康检查正常':failed?'连接不可用':up||families.length?'互联网可达性未检测':known?'等待连接':'等待状态'};
}

export function topology(data, radio) {
  const wan = data.wan;
  const uplink = data.uplink;
  const routes = Object.entries(data.routes ?? {}).filter(([family,device]) =>
    (family === 'ipv4' || family === 'ipv6') && data.routes?.status?.[family]!=='unknown' && typeof device === 'string' && device);
  const families = match => routes.filter(([,device])=>match(device))
    .map(([family])=>family === 'ipv4' ? 'IPv4' : 'IPv6');
  const isWired = device => connectionKind(device,data) === 'wired';
  const isCellular = device => connectionKind(device,data) === 'cellular';
  const wired = families(isWired);
  const cellular = families(isCellular);
  const matched = new Set([...wired,...cellular]);
  const other = routes.filter(([family])=>!matched.has(family === 'ipv4' ? 'IPv4' : 'IPv6'));
  const clients = data.lan?.devices;
  const counts = Array.isArray(clients) && !data.lan.stale ? {wired:0,wifi:0,usb:0,unknown:0} : null;
  if (counts) {
    for (const client of clients) {
      if (clientState(client) !== 'online') continue;
      counts[clientKind(client)]++;
    }
  }
  const wiredState = wired.length ? 'default' : uplink?.role === 'lan' ? 'lan' : wan?.up === true && wan?.kind!=='cellular' ? 'ready'
    : uplink?.carrier === false ? 'unplugged' : wan?.up === false ? 'down' : 'unknown';
  const cellularState = cellular.length ? 'default' : radio?.cell ? 'registered'
    : radio?.pending ? 'reading' : radio?.stale ? 'stale' : 'unknown';
  const ports = data.lan?.ports;
  return {
    routes,
    wired:{families:wired,state:wiredState,visible: Boolean(wired.length || (wan?.kind!=='cellular' && (wan?.protocol || wan?.device)) ||
      uplink?.port_mode || Array.isArray(ports) && ports.some(port=>port.name === 'wan'))},
    cellular:{families:cellular,state:cellularState,visible:Boolean(cellular.length || radio?.cell || radio?.model ||
      radio?.operator || uplink?.mode === 'usb' || uplink?.mode === 'phy' || uplink?.modems?.length)},
    other,counts
  };
}

export function clientState(client) {
  const state = client.online ?? client.active ?? client.connected;
  if (client.stale) return 'unknown';
  if (state === true || state === false) return state ? 'online' : 'offline';
  if (client.source === 'iwinfo-assoclist') return 'online';
  return 'unknown';
}

export function clientKind(client) {
  const type = String(client.type || '').toLowerCase();
  if (client.source === 'iwinfo-assoclist') return 'wifi';
  if (['wifi','wired','usb','unknown'].includes(client.connectionKind)) return client.connectionKind;
  if (/^(wi-?fi|wlan|无线)$/.test(type)) return 'wifi';
  return /^(有线|ethernet|wired|lan)$/.test(type) ? 'wired' : 'unknown';
}

export const clientPlatforms=Object.freeze({windows:'Windows',android:'Android',ios:'iOS',ipados:'iPadOS',macos:'macOS',other:'其他设备'});
export function clientPlatform(client) {
  if(!['ufp','dhcp-fingerprint','dhcp-hostname','manual'].includes(client.devicePlatformSource))return '';
  if(client.devicePlatform==='apple-mobile')return 'iOS / iPadOS';
  return Object.hasOwn(clientPlatforms,client.devicePlatform) ? clientPlatforms[client.devicePlatform] : '';
}

export function servingRadio(radio = {}, bearer) {
  radio ??= {};
  const {model,operator,stale,pending} = radio;
  // The sampler sets pending while the next AT read runs. Its last sample can
  // still be valid for the remainder of the upstream freshness window.
  if (stale) return {model,operator,stale,pending,age:radio.age};
  const cells = Array.isArray(radio.serving) ? radio.serving.filter(cell=>cell && !cell.stale) : [];
  const cell = cells.find(entry=>entry.rat === 'NR') || cells[0];
  if (!cell) return {model,operator,pending,age:radio.age};
  const mode = String(cell.networkMode || '').trim().toUpperCase();
  const tech = /NSA|EN-DC/.test(mode) ? '5G NSA' :
    /(^|[ -])SA$/.test(mode) ? '5G SA' :
    cell.rat === 'NR' ? '5G' : cell.rat === 'LTE' ? '4G LTE' : cell.rat;
  return {model,operator,cell,tech,bearer:bearer === 'usb' || bearer === 'phy' ? bearer.toUpperCase() : null};
}

function summarizeCarrierBandwidth(carriers) {
  const summary = {};
  for (const direction of ['dl','ul']) {
    const included = carriers.filter(row => row?.[direction + 'Configured'] !== false);
    const values = included.map(row => row?.[direction + 'BandwidthMHz']);
    const known = values.filter(value => Number.isFinite(value) && value > 0);
    summary[direction] = {
      mhz: known.reduce((sum,value) => sum + value, 0),
      partial: known.length < included.length
    };
  }
  return summary;
}

export function carrierAggregation(radio, tech) {
  if (radio?.stale) return {state:radio.pending && radio.age == null ? 'reading' : 'stale',groups:[],dual:false};

  const inventory = Array.isArray(radio?.carriers) ? radio.carriers : [];
  const serving = Array.isArray(radio?.serving) ? radio.serving.filter(row=>row && !row.stale) : [];
  const groups = [];
  // The network panel labels an NSA serving NR cell "nsa". It anchors the NR cell group.
  const roles = new Map([['pcc','pcc'],['nsa','pcc'],['scc','scc']]);
  const priority = {pcc:0,scc:1,unknown:2};
  for (const rat of ['NR','LTE']) {
    const nsaAnchor = rat === 'NR' && tech === '5G NSA'
      ? serving.find(row=>row.rat === 'NR' && row.role === 'nsa') : null;
    const rows = inventory.filter(row => row?.rat === rat && !row.stale &&
      (row.active !== false || (row.role === 'scc' && row.configured === true)) &&
      row.role !== 'neighbor').map(row => ({
      ...row,
      role: (row.roleKnown !== false && roles.get(row.role)) || 'unknown'
    }));
    if (nsaAnchor && !rows.some(row=>row.role === 'pcc')) {
      const anchor = rows.find(row=>Number.isInteger(row.channel) && row.channel === (nsaAnchor.carrierChannel ?? nsaAnchor.channel) &&
        (row.pci == null || nsaAnchor.pci == null || row.pci === nsaAnchor.pci));
      if (anchor) anchor.role = 'pcc';
    }
    rows.sort((a,b) => priority[a.role]-priority[b.role] || Number(b.active === true)-Number(a.active === true));
    const carriers = [];
    const channels = new Set();
    for (const row of rows) {
      // A channel represents at most one component carrier within a RAT.
      // PCI differences and repeated serving-cell reports cannot increase the CC count.
      if (Number.isInteger(row.channel)) {
        if (channels.has(row.channel)) continue;
        channels.add(row.channel);
      }
      carriers.push(row);
    }
    const servingPrimary = nsaAnchor || serving.find(row => row.rat === rat && row.role === 'pcc' && row.roleKnown !== false);
    if (!carriers.length && !servingPrimary) continue;
    const reportedPrimary = carriers.find(row => row.role === 'pcc');
    const primary = reportedPrimary && Number.isInteger(reportedPrimary.channel) ? reportedPrimary : null;
    const secondary = carriers.filter(row => row.role === 'scc' && Number.isInteger(row.channel));
    const active = secondary.filter(row => row.configured === true ? row.active === true : row.active !== false);
    const count = primary && active.length ? active.length + 1 : 0;
    const configuredCount = primary && secondary.some(row => row.configured === true)
      && secondary.length > active.length ? secondary.length + 1 : 0;
    const components = count || configuredCount ? [primary,...secondary] : [];
    const anchor = reportedPrimary || servingPrimary;
    const bandwidth = summarizeCarrierBandwidth([anchor,...active]);
    const configuredBandwidth = summarizeCarrierBandwidth([anchor,...secondary]);
    groups.push({rat,carriers,count,configuredCount,components,bandwidth,configuredBandwidth});
  }
  return {
    state:groups.some(group => group.count) ? 'aggregated' : groups.length ? 'reported' :
      radio?.pending ? 'reading' : 'unavailable',
    groups,
    dual:tech === '5G NSA' && ['LTE','NR'].every(rat=>serving.some(row=>row.rat === rat) ||
      groups.some(group=>group.rat === rat && group.carriers.some(row=>row.role === 'pcc' || row.active === true)))
  };
}

export function carrierBandwidthLabel(groups, direction, scope = 'active') {
  const readings = groups.map(group =>
    (scope === 'configured' ? group.configuredBandwidth : group.bandwidth)[direction]);
  const total = readings.reduce((sum,reading) => sum + reading.mhz, 0);
  if (!total) return '';
  return `${readings.some(reading => reading.partial) ? '已确认 ' : ''}${total} MHz`;
}

export function carrierGroupLabel({rat,count,configuredCount}) {
  const active = count ? `${rat} ${count}CC` : '';
  const configured = configuredCount ? `${active ? '' : `${rat} `}${configuredCount}CC 已配置` : '';
  return [active,configured].filter(Boolean).join(' · ');
}

export function portMatches(info, target) {
  return info?.port_mode === target && info.running_port_mode === target &&
    (target === 'auto' || info.role === target);
}

export function labelValue(value, unit = '') {
  return value == null || value === '' ? '—' : String(value) + unit;
}

export function temperatureReading(sample) {
  const stale = sample?.temperature_stale || sample?.stale;
  const value = sample?.temperature;
  if (stale) return {text:'—',hint:'温度数据已过期'};
  if (!Number.isFinite(value)) return {text:'—',hint:'暂无温度读数'};
  return {text:new Intl.NumberFormat('zh-CN',{maximumFractionDigits:1}).format(value)+' °C',hint:null};
}

export function trafficSeries(samples) {
  const end = samples.at(-1)?.time ?? 0;
  const elapsed = end - (samples[0]?.time ?? end);
  const windowMs = Math.min(300000,Math.max(30000,Math.ceil(elapsed/30000)*30000));
  const start = end - windowMs;
  const recent = samples.filter(sample=>sample.time >= start);
  const keys = ['down','up'];
  const valid = value => Number.isFinite(value) && value >= 0;
  const maximum = Math.max(0,...recent.flatMap(sample=>keys.map(key=>sample[key]).filter(valid)));
  const magnitude = 10 ** Math.floor(Math.log10(Math.max(1024,maximum)));
  const ceiling = Math.ceil(Math.max(1024,maximum) / magnitude) * magnitude;
  const count = recent.filter(sample=>keys.some(key=>valid(sample[key]))).length;
  const paths = keys.map(key=>{
    let previous;
    const parts = [];
    for (const sample of recent) {
      const value = sample[key];
      if (valid(value)) {
        const x = 600 * (sample.time-start) / windowMs;
        const y = 110 - 108 * value / ceiling;
        const join = previous != null && sample.time-previous <= 16500;
        parts.push((join ? 'L' : 'M')+x.toFixed(2)+' '+y.toFixed(2));
        previous = sample.time;
      } else previous = undefined;
    }
    return parts.join(' ');
  });
  return {paths,count,ceiling,windowMs};
}


// Same service-cell radio weighting as the mini program. The UI states the scope;
// bandwidth and carrier aggregation are separate metrics, not inferred bonuses.
export function radioScore(cell) {
  if (!Number.isFinite(cell?.rsrp) || !Number.isFinite(cell?.sinr)) return null;
  const scale = (value,min,max) => 10 * Math.min(1,Math.max(0,(value-min)/(max-min)));
  const value = Math.round((scale(cell.rsrp,-120,-75)*.45 + scale(cell.sinr,-5,30)*.55)*10)/10;
  const levels = [[8.5,'优秀'],[7,'良好'],[5,'一般'],[3,'较弱'],[0,'很差']];
  return {value,text:value.toFixed(1),label:levels.find(([minimum])=>value>=minimum)[1]};
}
