import {feature,supports,visible} from './features.js';
import {el, icon, statusList} from './ui.js';
import {carrierAggregation, connectionStatus, servingRadio, temperatureReading, topology, uptime} from './display.js';
import {patchReadings} from './readings.js';

import {foldMotion} from './motion.js';
const svgNamespace='http://www.w3.org/2000/svg';
const bands = {'2g':'2.4 GHz', '5g':'5 GHz', '6g':'6 GHz'};
const repeaterStates = {backup:'中继备用',active:'中继上网',connecting:'中继连接中',checking:'中继检测中',
  unreachable:'中继无法上网',conflict:'中继网段冲突',no_gateway:'中继缺少网关'};
const sourceTypes = [
  ['modem5g','蜂窝网络','cellular','cellular','#internet/cellular'],
  ['wan','有线 WAN','ethernet-port','wired','#internet/wired'],
  ['sios_sta','Wi-Fi 中继','wifi','repeater','#internet/repeater'],
  ['sios_usb','USB 上联','usb','usb_tether','#system/usb']
];
const routingModes = [
  ['failover','网络备份','wan-failover'],
  ['aggregate','网络聚合','wan-aggregate']
];
const groups = [
  ['wifi','Wi-Fi','wifi','#wifi'],
  ['ports','物理网口','ethernet-port','#devices/ports'],
  ['clients','在线设备','monitor-smartphone','#devices']
];

const number = (value, unit='') => Number.isFinite(value) ? value+' '+unit : '—';
const tone = state => ['active','backup','connected','idle','unknown','down'].includes(state) ? state : 'unknown';
const unknown = {label:'等待状态',tone:'unknown'};
const temp = sample => temperatureReading(sample).text;
const temperature = (label, sample) => el('div',{title:temperatureReading(sample).hint||null},
  el('span',{},label),el('strong',{},temp(sample)));

function sourceState(live, observed, mode) {
  if (live?.allocation > 0) return {label:mode==='aggregate' ? '分担 '+live.allocation+'%' : '正在上网',tone:'active'};
  if (live?.health==='online') return {label:'备用就绪',tone:'backup'};
  if (observed.state==='lan') return {label:'用作 LAN',tone:'idle'};
  if (observed.state==='unplugged') return {label:'未接网线',tone:'idle'};
  if (live?.health==='offline') return {label:live.up===true?'检测未通过':'未连接',tone:'down'};
  if (observed.families.length && observed.state!=='down') {
    return {label:observed.families.join(' / ')+' 出口',tone:'active'};
  }
  if (observed.state==='registered') return {label:'已注册',tone:'connected'};
  if (observed.state==='online' || observed.state==='connected') return {label:observed.label,tone:'connected'};
  if (observed.state==='down') return {label:'未连接',tone:'down'};
  return unknown;
}

function getSources(data, radio) {
  const links = data.wan?.ipv4_failover;
  const mode = data.wan?.ipv4_mode;
  return sourceTypes.filter(([, , ,kind])=>supports(kind)).map(([id,name,glyph,kind,href]) => {
    const wanDisabled = id==='wan' && data.uplink?.role==='lan';
    const live = wanDisabled ? null : (links?.[id] ?? (id==='modem5g'?links?.cellular:null));
    const observed = connectionStatus(data,kind);
    const ipv6 = !wanDisabled && observed.families.includes('IPv6');
    return {id,name,glyph,kind,href:wanDisabled?'#internet/ports?from=network':href,live,ipv6,wanDisabled,
      state:wanDisabled ? {label:'暂未启用',tone:'idle'} : sourceState(live,observed,mode),
      configured:id==='modem5g' || id==='wan' || !!live ||
        (id==='sios_sta' && !!data.lan?.repeater) || observed.families.length>0,
      line:id==='modem5g' ? [radio.operator,radio.tech].filter(Boolean).join(' · ') || '蜂窝状态待确认'
        : wanDisabled ? '两个网口均用作 LAN' : id==='sios_sta' ? data.lan?.repeater?.ssid || '无线中继' : ''};
  }).filter(source=>source.configured);
}

function routingPanel(data, sources, expanded, shown) {
  const mode = data.wan?.ipv4_mode;
  const ap = data.wan?.access_point === true;
  const known = mode === 'failover' || mode === 'aggregate';
  const active = sources.filter(source=>source.live?.allocation > 0);
  const waiting = sources.filter(source=>source.live?.health === 'online' && !active.includes(source));
  const names = lines=>lines.map(source=>source.name).join('、');
  const outlet = names(active) || (data.routes?.status?.ipv4 === 'absent' ? '暂无可用出口' : '待确认');
  const waitingText = names(waiting) || (known ? '暂无可用备用线路' : '待确认');
  const allocation = active.map(source=>[source.name,source.live.allocation+'%']);

  const policyState = (id) => {
    if (ap) return {state:'接入点模式',caption:'由上游路由器提供上网'};
    if (!known) return {state:'待确认',caption:'等待上网线路状态'};
    if (id === 'failover') return mode === id
      ? {state:'当前启用',caption:'当前出口 · '+outlet}
      : {state:'备用策略',caption:waitingText};
    if (mode !== id) return {state:'未开启',caption:'当前使用网络备份'};
    return {state:active.length > 1 ? '分担中' : '当前启用',
      caption:active.length === 1 ? '仅一条线路承载流量' :
        active.length > 1 ? active.length+' 条线路分担新连接' : '等待可用上联'};
  };

  const buttons = routingModes.filter(([id])=>supports(id==='failover'?'multiwan':'aggregation')).map(([id,label,glyph])=>{
    const {state,caption} = policyState(id);
    return el('button',{type:'button',class:'airmap-policy-button connection-item','data-policy':id,
      'data-reading-key':id,'data-active':known && !ap && mode === id ? '' : null,
      'aria-controls':'airmap-policy-details','aria-expanded':String(expanded === id)},
      el('span',{class:'connection-icon'},icon(glyph)),
      el('span',{class:'airmap-policy-copy'},
        el('strong',{class:'connection-name'},label),
        el('small',{},caption)),
      el('span',{class:'airmap-policy-state'},state),
      icon('chevron-right'));
  });

  const selected = routingModes.find(([id])=>id === shown);
  let details = [];
  if (selected) {
    const {state,caption} = policyState(shown);
    if (ap || !known) {
      details = [['当前状态',state],['上网线路',caption]];
    } else if (shown === 'failover') {
      details = [['当前状态',state],['当前出口',outlet],['可用备用线路',waitingText]];
    } else {
      details = [['当前状态',state],['参与分担',mode !== shown ? '未开启' : active.length+' 条'],
        ...(mode === shown ? allocation : [])];
    }
  }
  return el('section',{class:'airmap-routing',hidden:!buttons.length,'aria-label':'上网策略'},
    el('div',{class:'airmap-policies'},buttons),
    el('div',{id:'airmap-policy-details',class:'airmap-policy-fold',hidden:true},
      el('section',{class:'airmap-policy-details card','aria-labelledby':'airmap-policy-title'},
        selected ? el('div',{class:'card-header'},el('h2',{id:'airmap-policy-title'},selected[1]+'状态')) : null,
        selected ? el('div',{class:'group'},detailsList(details)) : null)));
}

function wifiReadings(lan) {
  const rows = Array.isArray(lan?.wireless) ? lan.wireless : [];
  const active = band => rows.some(row=>row.band===band && row.active===true);
  return Object.entries(bands).filter(([band])=>rows.some(row=>row.band===band)||lan?.repeater?.band===band).map(([band,label])=>{
    const repeater = lan?.repeater?.band===band ? lan.repeater : null;
    const names = [...new Set(rows.filter(row=>row.band===band && row.ssid).map(row=>row.ssid))].join('、');
    const status = lan?.stale ? unknown : repeater ? {
      label:repeaterStates[repeater.role] || '中继',
      tone:repeater.role==='active'?'active':repeater.role==='backup'?'backup':'idle'
    } : active(band) ? {label:'广播中',tone:'connected'} :
      rows.some(row=>row.band===band && row.active===false) ? {label:'未启用',tone:'idle'} : unknown;
    return {band,label,status,names:repeater?.ssid || names};
  });
}

function physicalPorts(data) {
  return (data.lan?.ports || []).map(port=>{
    const shared = port.name===(data.uplink?.wan_device || 'wan') && !!data.uplink?.port_mode;
    const role = shared ? data.uplink?.role : 'lan';
    const mode = shared ? data.uplink?.port_mode : null;
    const label = shared ? 'WAN/LAN' : port.label || port.name;
    const usage = port.iptv ? 'IPTV 专口' : port.lan_vlan ? 'VLAN 专口'
      : role==='wan' ? 'WAN 上联' : role==='lan' ? 'LAN 设备' : '角色待确认';
    const speed = port.carrier===true && port.speedMbps>0 ? port.speedMbps>=1000
      ? (port.speedMbps/1000)+' Gbps' : port.speedMbps+' Mbps' : '';
    const state = port.carrier===true ? {label:speed||'已连接',tone:'connected'}
      : port.carrier===false ? {label:'未接线',tone:'idle'} : unknown;
    return {id:port.name,label,usage,mode,state,duplex:port.duplex};
  });
}

function signalCard(radio) {
  const metrics = [['RSRP','rsrp','dBm'],['RSRQ','rsrq','dB'],['SINR','sinr','dB']];
  return el('div',{class:'airmap-signal'},metrics.map(([name,key,unit])=>
    el('div',{},el('span',{},name),el('strong',{},number(radio.cell?.[key],unit)))));
}

function statusBadge(state) {
  return el('span',{class:'airmap-state','data-tone':tone(state.tone)},state.label);
}

function node(id,title,glyph,state,selected,...content) {
  return el('button',{class:'airmap-node',type:'button','data-reading-key':id,'data-inspect':id,
    'data-tone':tone(state.tone),'aria-controls':'airmap-details','aria-pressed':String(selected===id)},
    el('span',{class:'airmap-node-head'},el('span',{class:'airmap-node-icon'},icon(glyph)),
      el('strong',{},title),statusBadge(state),icon(selected===id?'check':'chevron-right')),
    ...content);
}

function cpe(data, selected) {
  const label=data.board?.model || 'Sios';
  return el('div',{class:'airmap-core'},
    el('button',{type:'button',class:'airmap-cpe','data-inspect':'cpe','aria-controls':'airmap-details',
      'aria-pressed':String(selected==='cpe')},
      el('span',{class:'airmap-portrait','data-render':feature('swrt')?'photonicat':'default'},
        el('img',{class:'airmap-product',src:feature('swrt')?'./photonicat-1.png':'./icons/topology-device.svg',alt:'',draggable:'false'})),
      el('strong',{class:'airmap-device-name'},label,selected==='cpe'?icon('check'):null)),
    el('div',{class:'airmap-temps'},temperature('设备温度',data.system),temperature('模组温度',data.radio)));
}

function detailsList(rows) {
  return statusList(rows.map(([label,value])=>[label,value ?? '—']),true);
}

function inspect(data, sources, wifi, ports, counts, radio, selected) {
  const config = groups.find(([id])=>id===selected);
  const source = sources.find(entry=>entry.id===selected);
  const title=source?.name || config?.[1] || '本机状态';
  const href=source?.href || config?.[3] || '#system/about';
  let body;
  if (selected==='modem5g') {
    const cell = radio.cell;
    const ca = carrierAggregation(data.radio,radio.tech);
    const carrierText = ca.groups.map(group=>group.count ? group.rat+' '+group.count+' 载波'
      : group.configuredCount ? group.rat+' 已配置 '+group.configuredCount+' 载波' : '').filter(Boolean).join(' · ');
    body = detailsList([['运营商',radio.operator],['接入制式',radio.tech || data.radio?.networkGeneration],
      ['频段',cell?.band],['PCI',cell?.pci],['信道',cell?.channel],['小区带宽',number(cell?.dlBandwidthMHz,'MHz')],
      ['载波聚合',carrierText || null],['模组温度',temp(data.radio)],
      ['IPv4 分配',Number.isFinite(source?.live?.allocation) ? source.live.allocation+'%' : null],
      ['IPv6 出口',source?.ipv6?'正在使用':null]]);
  } else if (selected==='ports') {
    body = detailsList(ports.map(port=>[port.label,[port.usage,port.state.label,
      port.duplex==='full'?'全双工':port.duplex==='half'?'半双工':'',
      port.mode==='auto'?'自动识别':port.mode==='lan'?'固定 LAN':port.mode==='wan'?'固定 WAN':''].filter(Boolean).join(' · ')]));
  } else if (selected==='wifi') {
    body = detailsList([...wifi.map(row=>[row.label,[row.names,row.status.label].filter(Boolean).join(' · ')]),
      ...(data.lan?.mlo ? [['Wi-Fi 7 MLO',[data.lan.mlo.ssid,Number.isInteger(data.lan.mlo.links)
        ? data.lan.mlo.links+' 条 AP 链路' : '链路状态待确认'].filter(Boolean).join(' · ')]] : [])]);
  } else if (selected==='clients') {
    body = detailsList([['Wi-Fi',counts?.wifi],['网线',counts?.wired],['USB 供网',counts?.usb],
      ['连接方式未知',counts?.unknown],['在线状态未知',data.lan?.stale || !Array.isArray(data.lan?.devices)
        ? null : data.lan.devices.filter(row=>row.stale || (row.online ?? row.active ?? row.connected)==null
          && row.source!=='iwinfo-assoclist').length]]);
  } else if (selected==='cpe') {
    body = detailsList([['机型',data.board?.model],['运行时间',data.system?.stale?null:uptime(data.system?.uptime)],
      ['设备温度',temp(data.system)],['模组温度',temp(data.radio)]]);
  } else if (source?.wanDisabled) {
    body = detailsList([['连接状态',source.state.label],['网口角色',source.line]]);
  } else {
    body = detailsList([['连接状态',source?.state.label],['IPv4 分配',Number.isFinite(source?.live?.allocation)
      ? source.live.allocation+'%' : null],['IPv6 出口',source?.ipv6?'正在使用':null],
      ...(source?.line ? [['上游网络',source.line]] : [])]);
  }
  return el('section',{class:'airmap-inspector card',id:'airmap-details','data-inspector':selected,'aria-labelledby':'airmap-details-title'},
    el('div',{class:'card-header airmap-inspect-head'},el('h2',{id:'airmap-details-title'},title+'详情'),
      visible(href)?el('a',{href},'查看设置',icon('chevron-right')):null),
    el('div',{class:'group'},body));
}

function diagram(data, selected, expanded, shown) {
  const radio=servingRadio(data.radio,data.uplink?.mode);
  const sources=getSources(data,radio);
  const wifi=wifiReadings(data.lan);
  const ports=physicalPorts(data);
  const {counts}=topology(data,radio);
  const clients=counts ? Object.values(counts).reduce((total,n)=>total+n,0) : null;
  const connectedPorts=ports.filter(port=>port.state.tone==='connected').length;
  const hasWifi=wifi.some(row=>row.status.tone==='connected');
  const rows=sources.map(source=>node(source.id,source.name,source.glyph,source.state,selected,
    source.line ? el('small',{class:'airmap-node-sub'},source.line) : null,
    source.id==='modem5g'?signalCard(radio):null));
  const links=document.createElementNS(svgNamespace,'svg');
  links.setAttribute('class','airmap-links');
  links.setAttribute('aria-hidden','true');
  links.setAttribute('focusable','false');
  const stage=el('div',{class:'airmap-stage'},links,
      el('section',{class:'airmap-lane airmap-lane-in','aria-label':'上网线路'},
        el('h2',{},'上网线路'),el('div',{class:'airmap-nodes'},rows)),
      cpe(data,selected),
      el('section',{class:'airmap-lane airmap-lane-out','aria-label':'局域网'},
        el('h2',{},'局域网'),el('div',{class:'airmap-nodes'},
          feature('ports') && node('ports','物理网口','ethernet-port',{label:ports.length ? connectedPorts+' 个已连接' : '待读取',tone:connectedPorts?'connected':'idle'},selected,
            el('span',{class:'airmap-pills'},ports.map(port=>el('span',{'data-tone':port.state.tone},
              port.label,el('b',{},port.state.label))))),
          supports('wireless') && node('wifi','Wi-Fi','wifi',{label:hasWifi?'广播中':wifi.some(row=>row.status===unknown)?'待读取':'未广播',
            tone:hasWifi?'connected':'idle'},selected,
            el('span',{class:'airmap-pills'},wifi.map(row=>el('span',{'data-tone':row.status.tone},row.label,
              row.status.label==='广播中'?null:el('b',{},row.status.label))))),
          feature('clients') && node('clients','在线设备','monitor-smartphone',{label:clients==null?'待读取':clients+' 台',tone:clients?'connected':'idle'},selected,
            counts ? el('small',{class:'airmap-node-sub'},['无线 '+counts.wifi,'网线 '+counts.wired,
              counts.usb?'USB '+counts.usb:'',counts.unknown?'未识别 '+counts.unknown:''].filter(Boolean).join(' · ')) : null))));
  return el('div',{class:'airmap'},routingPanel(data,sources,expanded,shown),
    el('section',{class:'airmap-graph summary-card','aria-label':'网络连接'},stage),
    inspect(data,sources,wifi,ports,counts,radio,selected));
}

function linkPath(cssClass,coordinates,attributes={}) {
  const path=document.createElementNS(svgNamespace,'path');
  for (const [key,value] of Object.entries({class:cssClass,d:coordinates.join(' '),...attributes}))
    path.setAttribute(key,value);
  return path;
}

function positionDiagram(stage,links,previous) {
  const core=stage.querySelector('.airmap-core');
  const portrait=core.querySelector('.airmap-portrait');
  const frame=links.getBoundingClientRect();
  const product=portrait.getBoundingClientRect();
  core.style.setProperty('--hub-x',(portrait.offsetLeft+portrait.offsetWidth/2)+'px');
  core.style.setProperty('--hub-y',(portrait.offsetTop+portrait.offsetHeight/2)+'px');
  if (!frame.width || !frame.height) return previous;
  const hubY=product.top+product.height/2-frame.top;
  const layout=[...stage.querySelectorAll('.airmap-lane')].map(lane=>{
    const side=lane.classList.contains('airmap-lane-in')?-1:1;
    const column=lane.querySelector('.airmap-nodes');
    const bounds=column.getBoundingClientRect();
    const edgeX=(side<0?bounds.right:bounds.left)-frame.left-side*5;
    const hubX=(side<0?product.left:product.right)-frame.left+side*5;
    const railX=edgeX+(hubX-edgeX)*.24;
    const endpoints=[...column.querySelectorAll('.airmap-node')].map(row=>{
      const head=row.querySelector('.airmap-node-head').getBoundingClientRect();
      return {id:row.dataset.inspect,tone:row.dataset.tone,y:head.top+head.height/2-frame.top};
    });
    return {side,hubX,railX,edgeX,endpoints};
  }).filter(lane=>lane.endpoints.length);
  const signature=JSON.stringify([frame.width,frame.height,hubY,layout]);
  if(signature===previous)return previous;

  const paths=[];
  for (const {side,hubX,railX,edgeX,endpoints} of layout){
    const top=Math.min(hubY,endpoints[0].y);
    const bottom=Math.max(hubY,endpoints.at(-1).y);
    const radius=Math.min(5,Math.abs(edgeX-railX)/3);
    paths.push(linkPath('airmap-link-trunk',['M',hubX,hubY,'H',railX,
      'M',railX,Math.min(hubY,top+radius),'V',Math.max(hubY,bottom-radius)],{'data-side':side<0?'left':'right'}));
    for (const {id,tone,y} of endpoints){
      const elbow=y===top&&y<hubY?1:y===bottom&&y>hubY?-1:0;
      const turn=Math.min(radius,Math.abs(y-hubY));
      const lead=elbow?['M',railX,y+elbow*turn,'Q',railX,y,railX+side*turn,y]:['M',railX,y];
      paths.push(linkPath('airmap-link-branch',[...lead,'H',edgeX],{'data-route':id,'data-tone':tone}));
    }
  }
  links.setAttribute('viewBox',['0','0',frame.width,frame.height].join(' '));
  links.replaceChildren(...paths);
  return signature;
}

export function topologyPanel(initial) {
  let data=initial,selected=supports('cellular')?'modem5g':'cpe',expanded=null,shown=null,animation,observer,played=false;
  const map=diagram(data,selected,expanded,shown);
  const screen=el('div',{class:'airmap-view'},map);
  const stage=map.querySelector('.airmap-stage');
  const policyFold=map.querySelector('.airmap-policy-fold');
  const policyDetails=policyFold.firstElementChild;
  const togglePolicy=foldMotion(policyFold);
  const links=stage.querySelector('.airmap-links');
  const preserved=new Set([policyFold,links]);
  let layout;
  const position=()=>{layout=positionDiagram(stage,links,layout);};
  const render=()=>{
    const next=diagram(data,selected,expanded,shown);
    patchReadings(policyDetails,next.querySelector('.airmap-policy-details'));
    patchReadings(map,next,preserved);
    position();
  };
  screen.addEventListener('click',event=>{
    const policy=event.target.closest('button[data-policy]');
    if (policy && screen.contains(policy)) {
      const next=expanded === policy.dataset.policy ? null : policy.dataset.policy;
      togglePolicy(Boolean(next),{update:()=>{
        expanded=next;
        if(next)shown=next;
        render();
      }});
      return;
    }
    const target=event.target.closest('button[data-inspect]');
    if (!target || !screen.contains(target)) return;
    selected=target.dataset.inspect;
    render();
    const details=screen.querySelector('.airmap-inspector');
    if (details.getBoundingClientRect().top>window.innerHeight-96) {
      details.scrollIntoView({block:'nearest',behavior:matchMedia('(prefers-reduced-motion: reduce)').matches?'instant':'smooth'});
    }
  });
  screen.updateOverview=next=>{
    data=next;
    if (selected!=='modem5g' && sourceTypes.some(([id])=>id===selected)
      && !getSources(data,servingRadio(data.radio)).some(source=>source.id===selected)) selected=supports('cellular')?'modem5g':'cpe';
    render();
  };
  screen.mount=()=>{
    position();
    observer?.disconnect();
    observer=new ResizeObserver(position);
    for (const item of [stage,...stage.querySelectorAll('.airmap-nodes,.airmap-portrait')]) observer.observe(item);
    const gsap=globalThis.gsap;
    if (!gsap || animation || document.hidden) return;
    animation=gsap.matchMedia();
    animation.add('(prefers-reduced-motion: no-preference)',()=>{
      if (played) return;
      played=true;
      const core=stage.querySelector('.airmap-core');
      const product=core.querySelector('.airmap-product');
      const signature=el('span',{class:'airmap-intro','aria-hidden':'true',lang:'en'},'Sios');
      const stroke=el('span',{class:'airmap-intro-stroke'});
      signature.append(stroke);
      core.append(signature);

      const reset=()=>{
        signature.remove();
        for (const property of ['--wire-opacity','--portrait-halo-opacity']) screen.style.removeProperty(property);
      };
      gsap.set(screen,{'--wire-opacity':0,'--portrait-halo-opacity':0});
      gsap.set(product,{autoAlpha:0,y:5});
      gsap.timeline({defaults:{ease:'power2.out'},onComplete:reset})
        .from(signature,{opacity:0,y:5,duration:.19},0)
        .from(stroke,{scaleX:0,duration:.25},.08)
        .to(signature,{opacity:0,y:-4,duration:.17,onComplete:()=>signature.remove()},.24)
        .to(screen,{'--portrait-halo-opacity':1,duration:.32},'>')
        .to(product,{autoAlpha:1,y:0,duration:.31,clearProps:'transform,opacity,visibility'},.39)
        .to(screen,{'--wire-opacity':1,duration:.27},.46);
      return reset;
    },screen);
  };
  screen.dispose=()=>{
    observer?.disconnect();
    togglePolicy.finish();
    animation?.revert();
  };
  return screen;
}
