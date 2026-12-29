import {writable} from './features.js';
import {integratedProfile} from './display.js';
import {button,el,card,field,formSection,hint,icon,iconButton,passwordField,select,settingRow,settingsPage,statusList} from './ui.js';

const names={wired:'有线 WAN',cellular:'蜂窝网络',repeater:'Wi-Fi 中继',usb_tether:'USB 共享上网'};
const glyphs={wired:'ethernet-port',cellular:'cellular',repeater:'wifi',usb_tether:'usb'};
const lineReason={no_route:'路由未就绪',debouncing:'探测波动，保留当前线路',probe_failed:'探测未通过',recovering:'等待恢复确认',single_link:'单线路直连'};
const health={online:'在线',offline:'离线',disabled:'未监测',connecting:'连接中',disconnecting:'断开中',unknown:'未知'};
function usbLine(data) {
  if (!data?.policy) return null;
  const policy = {backup:'备用线路',direct:'优先出口',aggregate:'多连接分流'};
  const allocation = Number.isFinite(data.allocation) ? ` · IPv4 分配 ${data.allocation}%` : '';
  return card(null, settingRow('USB 上联','#system/usb','usb-connector',policy[data.policy],(health[data.health] || '等待线路检测') + allocation));
}
function lineOrder(initial,editable,rank){
  const rows=new Map();
  const value=el('input',{type:'hidden',name:'order',value:initial.join(',')});
  const list=el('ol',{class:'wan-order','aria-label':'线路优先级'}),notice=el('span',{class:'sr-only',role:'status'});
  function move(key,delta){
    if(!editable||value.disabled)return;
    const order=value.value.split(','),i=order.indexOf(key),j=i+delta;
    if(i<0 || j<0 || j>=order.length)return;
    [order[i],order[j]]=[order[j],order[i]];value.value=order.join(',');
    draw();
    value.dispatchEvent(new Event('change',{bubbles:true}));notice.textContent=`${names[key]}已移至${rank(j)}`;
    const r=rows.get(key),btn=delta<0?r.up:r.down;(btn.disabled?(delta<0?r.down:r.up):btn).focus();
  }
  function draw(){
    const order=value.value.split(',');
    order.forEach((k,i)=>{const r=rows.get(k);if(!r)return;r.role.textContent=rank(i);r.up.disabled=i===0||value.disabled;r.down.disabled=i===order.length-1||value.disabled;
      if(list.children[i]!==r.node)list.insertBefore(r.node,list.children[i]||null);
    });
  }
  function add(k,role,content){
    const up=iconButton(`上移${names[k]}`,'arrow-up',()=>move(k,-1)),down=iconButton(`下移${names[k]}`,'arrow-down',()=>move(k,1));
    const node=el('li',{'data-line':k},role,el('span',{class:'wan-icon'},icon(glyphs[k])),...content,
      editable?el('span',{class:'wan-movers'},up,down):null);
    const row={node,role,up,down};rows.set(k,row);return row;
  }
  return {value,list,notice,rows,draw,add};
}

export function multiwanPage(data,form,features={}){
  const lines=data.lines||[],initial=lines.map(r=>r.key);
  const editable=data.supported && initial.length>=2;
  let editor;
  const {value,list,notice,rows,draw,add}=lineOrder(initial,editable,i=>i===0?'主线':'备用 '+i);
  function reading(r,v){
    const text=[v?.up===true?'已连接':v?.up===false?'未连接':'链路未知',`健康检测：${lineReason[v?.reason]||health[v?.health]||'未知'}`].join(' · ');
    if(r.detail.textContent!==text)r.detail.textContent=text;
    const active=Number.isFinite(v?.allocation)&&v.allocation>0;
    const state=active?'正在使用':v?.allocation===0 && v?.health==='online'?'备用就绪':Number.isFinite(v?.allocation)?'未使用':'出口未知';
    if(r.state.textContent!==state)r.state.textContent=state;r.state.classList.toggle('good',active);
    r.state.title=Number.isFinite(v?.allocation)?`IPv4 策略分配：${v.allocation}%`:'IPv4 策略分配未知';
  }
  for(const line of lines){
    const k=line.key,role=el('span',{class:'wan-rank'}),detail=el('small'),state=el('span',{class:'tag'});
    const r=add(k,role,[el('div',{class:'wan-copy'},el('strong',{},names[k]),detail),state]);
    Object.assign(r,{detail,state});reading(r,line);
  }
  if(editable){
    editor=form('multiwan',{...data,draftKey:[...initial].sort().join(',')},[
      formSection('主备顺序','IPv4 新连接使用排在最前的健康线路。主线恢复后自动优先使用，已有连接可能需要重连。',value,list,notice)
    ],({order})=>({order:order.split(',')}));
    const base=editor.refreshAvailability;editor.refreshAvailability=()=>{base();draw();editor.querySelector('[type="submit"]').disabled ||= value.value===initial.join(',');};
    editor.addEventListener('draftchange',editor.refreshAvailability);editor.refreshAvailability();
  }else draw();
  const more=[features.repeater&&!initial.includes('repeater')?settingRow('接入 Wi-Fi 中继','#internet/repeater','wifi'):null,
    features.usb_tether&&!initial.includes('usb_tether')?settingRow('接入 USB 共享上网',integratedProfile() ? '#system/usb' : '#internet/usb/tether',integratedProfile() ? 'usb-connector' : 'usb'):null].filter(Boolean);
  const screen=settingsPage(editable?card(null,editor):card('主备顺序不可编辑',hint(data.reason||'当前没有可排序的线路。'),lines.length?list:null),editable&&more.length?card('添加备用线路',...more):null,
    usbLine(data.usb),card(null,settingRow('网络聚合','#internet/aggregation','wan-aggregate',data.aggregating?'已开启':'','让多条上联同时承载新连接')));
  screen.updateMultiwan=live=>{for(const line of lines)reading(rows.get(line.key),live?.[line.id]);};return screen;
}

export function aggregationPage(data,form,refresh){
  const refreshButton=button('刷新线路状态',refresh,{icon:'refresh-cw'});
  if(!data.supported)return settingsPage(card('网络聚合不可配置',hint(data.reason||'未检测到兼容的 MWAN3 策略。'),refreshButton));
  const lines=data.lines||[],on=el('input',{type:'checkbox',name:'enabled',checked:!!data.enabled,'aria-label':'启用网络聚合'});
  const options=lines.map(r=>({r,on:el('input',{type:'checkbox',name:`line_${r.key}`,checked:!!r.selected,'aria-label':names[r.key]})}));
  const initial=lines.map(r=>r.key);
  const sortable=data.order_supported===true&&initial.length>1&&writable('aggregation')&&writable('multiwan');
  const {value,list,notice,draw,add}=lineOrder(initial,sortable,i=>'第 '+(i+1)+' 位');
  const rows=sortable?list:el('div',{class:'aggregation-lines'});
  for(const {r,on:box} of options){
    const detail=r.up===true?lineReason[r.reason]||health[r.health]||'状态未知':r.up===false?'未连接':'状态未知';
    const label=el('label',{class:'aggregation-line check-label'},
      sortable?null:el('span',{class:'wan-icon'},icon(glyphs[r.key])),
      el('span',{class:'aggregation-copy'},el('strong',{},names[r.key]),el('small',{},detail)),box);
    if(sortable)add(r.key,el('span',{class:'wan-rank'}),[label]);
    else rows.append(label);
  }
  if(sortable)draw();
  const reordered=()=>sortable&&value.value!==initial.join(',');
  const selectionHint=el('p',{class:'hint',role:'status'});
  const online=r=>r.up===true&&r.health==='online';
  const editor=form('aggregation',{...data,draftKey:initial.slice().sort().join(',')+(sortable?':order':'')},[
    el('label',{class:'check-label'},on,'启用网络聚合'),
    formSection('聚合线路',sortable?'已选线路同时分流。未选线路按顺序接替，关闭聚合后全部线路按此顺序备份。':null,
      sortable?value:null,rows,sortable?notice:null,selectionHint)
  ],()=>({enabled:on.checked,lines:options.filter(v=>v.on.checked).map(v=>v.r.key),
    ...(reordered()?{order:value.value.split(',')}:{})}));
  const base=editor.refreshAvailability;
  const sync=()=>{
    if(sortable)draw();
    for(const option of options)option.on.disabled=on.disabled||!on.checked;
    base();
    const selected=options.filter(v=>v.on.checked&&online(v.r)).length;
    const changed=reordered()||on.checked!==!!data.enabled||on.checked&&options.some(v=>v.on.checked!==!!v.r.selected);
    const text=!on.checked?'关闭后恢复网络备份顺序。':`已选在线线路 ${selected} 条，至少需要 2 条。`;
    if(selectionHint.textContent!==text)selectionHint.textContent=text;
    editor.querySelector('[type="submit"]').disabled ||= !changed||on.checked&&selected<2;
  };
  editor.refreshAvailability=sync;editor.addEventListener('change',sync);editor.addEventListener('draftchange',sync);sync();
  const count=data.participants||0;
  return settingsPage(card('当前状态',statusList([['模式',data.enabled?'网络聚合':'网络备份'],['参与聚合',data.enabled?`${count} 条${count<2?' · 未达到聚合条件':''}`:'未开启']]),el('div',{class:'maintenance-actions'},refreshButton)),
    usbLine(data.usb),card('IPv4 多连接聚合',editor,hint('并行连接可以分流，单个连接不会叠加。两条 100 Mbps 线路不保证达到 200 Mbps。聚合线路全部离线时，未选线路按主备顺序接替。')));
}

export function ddnsPage(data,form){
  if(!data.supported)return settingsPage(card('动态 DNS 不可用',hint(data.reason)));
  if(!Array.isArray(data.interfaces)||!data.interfaces.length)return settingsPage(card('动态 DNS',hint('暂无可用上联接口，无法配置动态 DNS。')));
  const text=(name,value,attrs)=>el('input',{name,value,autocapitalize:'off',spellcheck:false,...attrs});
  const label=text('label',data.label||'',{required:true,maxlength:63,placeholder:'例如 my-router'});
  const token=text('token','',{type:'password',autocomplete:'new-password',required:!data.configured,maxlength:36,placeholder:data.configured?'留空保留已有令牌':'DuckDNS 令牌'});
  const source=select('interface',Object.fromEntries(data.interfaces.map(id=>[id,id==='wan'?'有线 WAN':'蜂窝 · '+id])),data.interface||(data.interfaces.includes('wan')?'wan':data.interfaces[0]));
  const enabled=select('enabled',{'false':'暂停','true':'启用'},String(data.configured ? data.enabled : true));
  return settingsPage(card(null,form('ddns',data,[
    formSection('DuckDNS · IPv4','域名后缀为 .duckdns.org。仅使用所选接口的地址；运营商内网不等于公网可访问。',field('域名前缀',label),field('上联接口',source),field('访问令牌',passwordField(token,'显示或隐藏访问令牌'))),
    formSection('此域名的自动更新','仅影响此 DuckDNS 域名。启用后可能立即发布记录；关闭自动更新不会撤回已发布的 DNS 记录。',field('更新状态',enabled))
  ],()=>({enabled:enabled.value==='true'}))));
}
