import {supports} from './features.js';
import {select,field,button, card, el, hint, icon, pageMessage, settingRow, settingsPage, statusList} from './ui.js';

export function accelerationHeader(glyph, title, detail, control) {
  return el('div',{class:'acceleration-heading'},
    el('span',{class:'setting-symbol','data-glyph':glyph},icon(glyph)),
    el('div',{class:'acceleration-copy'},el('h2',{},title),detail?el('small',{},detail):null),
    control);
}

export const profiles=[
  ['智能均衡','balance','带宽按需共享。优先照顾游戏和通话，识别到直播推流时单独调度上行。'],
  ['高速率','speed','保留流量原有的优先级，适合下载和大文件传输。'],
  ['直播','broadcast','优先转发可识别的推流和带视频标记的流量。'],
  ['低延迟','latency','优先转发交互小包，让大流量进入后台队列。']
];
const capable=q=>typeof q?.profile==='string' && /^[0-3]$/.test(q.profile);
export const mode=q=>capable(q)?profiles[q.profile][0]:'基础调度';

export const outdated=q=>q?.stale===true || q?.metrics?.stale===true;
function liveData(q){
  if(!outdated(q))return q;
  // Keep the configuration visible, but never reuse an old activity signal.
  return {...q,stale:true,interactive:false,metrics:null};
}

export async function applyPolicy(call,change){
  // A separate cancellation scope avoids reusing a poll started before this click.
  const before=await call('hnat_qos',{},new AbortController().signal);
  if(outdated(before)||before?.available!==true||before.enabled!==(change.expected==='on')||
    (capable(before)?before.profile:undefined)!==change.expected_profile||(before.peer||undefined)!==change.expected_peer)
    throw new Error('调度状态已变化或已过期，请刷新后重试。');
  await call('hnat_qos_save',change);
  const current=await call('hnat_qos',{});
  if(outdated(current)||current?.available!==true||current.enabled!==(change.mode==='on')||
    (change.profile!=null&&current.profile!==change.profile)||
    (change.peer!=null&&current.peer!==change.peer))
    throw new Error('驱动回读与所选策略不一致，请刷新后重试。');
  return current;
}

export function qosLink(q,error) {
  const label=error?'读取失败':outdated(q)?'数据已过期':q?.available!==true?'不可用':
    q.enabled===false?'已关闭':q.enabled===true?mode(q):'状态未知';
  return card(null,settingRow('智能网络中心','#internet/acceleration/qos',
    'traffic-priority',label,'调度模式与流量分类'));
}

function gamePanel(q,base){
  const m=q.metrics;
  if(!q.enabled)return null;
  const supported=Number.isSafeInteger(m?.game_flows) && m.game_flows>=0;
  const state=outdated(q)?'数据已过期':q.profile==='1'?'高速率模式暂停识别':!supported?'暂无识别读数':
    m.game_flows>0?'识别到疑似游戏流量':'等待游戏流量';
  const bytes=k=>amount(m[k]-(base && m[k]>=base[k]?base[k]:0));
  return card(null,el('div',{class:'game-panel'},
    el('div',{class:'game-heading'},el('i',{'aria-hidden':'true'}),el('strong',{},'游戏优先'),el('small',{},state)),
    supported?statusList([
      ['游戏流量估算',bytes('game')],
      ['识别上行',bytes('game_up')],['识别下行',bytes('game_down')]
    ]):null,
    hint(supported?(base?'本次测量':'本次启动累计')+' · 按双向 UDP 流量特征估算。识别流量不代表硬件实际发送量。':
      '当前驱动未提供游戏识别和专用队列计数。')));
}

function feedback(q,base) {
  const m=q.metrics;
  if(!q.enabled || q.active!==true || outdated(q))return null;
  if(m?.handshake_samples!=null && q.profile==='0'){
    const ms=n=>n>0?n+' ms':'等待采样';
    const direction=m.fair_up && m.fair_down?'上下行':m.fair_up?'上行':m.fair_down?'下行':'';
    const reason=m.queue_fault?'硬件队列回读异常':direction?direction+'有多台设备同时使用带宽':
      m.delay_high?'负载下建连延迟持续升高':
      !m.idle_ms?'等待同一服务器的空闲连接样本':'未检测到持续拥塞';
    return card('实时调度',el('div',{class:'qos-live'},
      el('strong',{},reason),
      statusList([['空闲延迟基线',ms(m.idle_ms)],['最近建连延迟',ms(m.handshake_ms)],
        ...(Number.isFinite(m.ppe_bytes)?[['PPE 采样',amount(m.ppe_bytes)]]:[]),
        ...(Number.isFinite(m.preferred_packets)?[['优先设备选队',m.preferred_packets+' 次']]:[]),
        ['上行公平调度',m.fair_up?'检测到争用':'待命'],['下行公平调度',m.fair_down?'检测到争用':'待命']]),
      hint('根据蜂窝网络的 TCP 建连时间估算，同一服务器至少采集三次空闲样本。超过 30 秒没有新读数时暂不显示。选队次数不代表实际发送量。')));
  }
  if(m?.cap_up==null)return null;
  const rate=n=>Number.isFinite(n)?(n/1000).toFixed(1)+' Mbps':'—';
  const time=n=>n==null?'—':n+' ms';
  const limit=n=>n?n+' Mbps':'不限';
  const reason=!q.active?'等待硬件转发就绪':!m.sampled?'等待蜂窝 IPv4 采样':
    !m.rtt?'未收到探测响应，暂停动态限速':q.profile==='1'?'按原始优先级转发，不限制速率':
    m.cap_up||m.cap_down?'持续负载伴随延迟上升，正在限制后台队列':
    !m.idle?'等待空闲延迟基线':q.profile==='0'&&!q.interactive?'未检测到持续交互，后台不限速':
    '优先调度敏感流量，后台不限速';
  const cells=[['蜂窝上行',rate(m.up_kbps)],['蜂窝下行',rate(m.down_kbps)],
    ['当前往返',time(m.rtt)],['延迟抖动',time(m.jitter)]];
  const rows=[['空闲 / 负载延迟',time(m.idle)+' / '+time(m.loaded)],
    ['探测丢包',m.loss==null?'—':m.loss+'%'],
    ['后台上行上限',limit(m.cap_up)],['后台下行上限 · 每个出口',limit(m.cap_down)]];
  if(base){
    const coverage=(dir,total)=>{
      const delta=k=>m[k]-base[k];
      const all=delta(total), v4=delta('v4_'+dir), v6=delta('v6_'+dir);
      return m.sampled>base.sampled && all>0 && v4>=0 && v6>=0 && v4+v6<=all?
        ((v4+v6)*100/all).toFixed(1)+'%':'—';
    };
    rows.push(['硬件转发估算 · 上行 / 下行',coverage('up','tx')+' / '+coverage('down','rx')]);
  }
  return card('实时调度',el('div',{class:'qos-live'},
    el('strong',{},reason),
    el('div',{class:'qos-grid'},cells.map(([label,v])=>el('div',{},el('small',{},label),el('b',{},v)))),
    statusList(rows),
    hint('延迟来自蜂窝 IPv4 探测，丢包按最近最多 16 次统计。'+(base?'转发占比按本次测量估算，计数不同步时显示 —。':''))));
}

const serviceTypes=[
  ['game','游戏','#9061ef'],
  ['live','直播推流','#f45155'],['small','其他交互','#49bcab'],
  ['rtc','社交通信','#ff9538'],['web','网页与加密传输','#4ab4ed'],
  ['video','影音娱乐','#51b451'],['download','大流量下载','#ecbb27'],
  ['dns','域名解析','#8d9acc'],['other','其他流量','#949baa']
];
function legendRow(index,name,number,percent,palette){
  const dot=el('i',{'aria-hidden':'true'});
  dot.style.backgroundColor=palette[index];
  return el('div',{class:'traffic-row'},el('span',{},dot,name),number,percent);
}

// Reserve one round marker for every tiny nonzero share. Scale the rest
// proportionally into the remaining space. Numeric labels use raw counters.
function ringAngles(values,minimum){
  let available=2*Math.PI, remaining=values.reduce((a,b)=>a+b,0);
  const angles=values.map(()=>0);
  for(const i of values.map((_,i)=>i).sort((a,b)=>values[a]-values[b])){
    if(!values[i])continue;
    const angle=Math.max(minimum,available*values[i]/remaining);
    angles[i]=angle;
    available-=angle;
    remaining-=values[i];
  }
  return angles;
}
function trafficRing(caption,palette,...content){
  const canvas=el('canvas',{width:480,height:480,'aria-hidden':'true'});
  const node=el('div',{class:'scene-ring'},canvas,
    el('div',{class:'scene-center'},el('small',{},caption),content));
  const ctx=canvas.getContext('2d');
  ctx.scale(2,2);
  ctx.translate(120,120);
  const tau=2*Math.PI, radius=103, width=22;
  function draw(values){
    ctx.clearRect(-120,-120,240,240);
    const total=values.reduce((a,b)=>a+b,0);
    const single=values.filter(v=>v>0).length===1;
    ctx.lineWidth=width;
    if(!total){
      ctx.beginPath();ctx.arc(0,0,radius,0,tau);
      ctx.strokeStyle='rgba(143,151,170,.19)';ctx.stroke();
      return;
    }
    const inset=Math.asin(width/(2*radius))+.021;
    const angles=ringAngles(values,2*inset);
    let start=-Math.PI/2;
    angles.forEach((angle,i)=>{
      if(!angle)return;
      const end=start+angle;
      ctx.beginPath();
      if(!single && angle<=2*inset+1e-8){
        const mid=start+angle/2;
        ctx.arc(radius*Math.cos(mid),radius*Math.sin(mid),width/2,0,tau);
        ctx.fillStyle=palette[i];
        ctx.fill();
      }else{
        ctx.lineCap=single?'butt':'round';
        ctx.arc(0,0,radius,start+(single?0:inset),end-(single?0:inset));
        ctx.strokeStyle=palette[i];
        ctx.stroke();
      }
      start=end;
    });
  }
  let last,frame;
  function update(values){
    const total=values.reduce((a,b)=>a+b,0);
    const next=values.map(v=>total?v/total:0);
    cancelAnimationFrame(frame);
    if(last && last.some(Boolean) && total && node.isConnected &&
       !matchMedia('(prefers-reduced-motion: reduce)').matches){
      const from=last,begin=performance.now();
      const step=t=>{
        if(!node.isConnected)return;
        const f=Math.min(1,Math.max(0,(t-begin)/380));
        draw(next.map((v,i)=>v+(from[i]-v)*(1-f)**3));
        if(f<1)frame=requestAnimationFrame(step);
      };
      frame=requestAnimationFrame(step);
    }else draw(next);
    last=next;
  }
  return {node,update};
}

function classification(){
  const value=el('b'),unit=el('small');
  const ring=trafficRing('已分类流量',serviceTypes.map(t=>t[2]),value,unit);
  const rows=serviceTypes.map(([,name],i)=>{
    const bytes=el('b'),share=el('small');
    return {bytes,share,node:legendRow(i,name,bytes,share,serviceTypes.map(t=>t[2]))};
  });
  const note=hint('');
  const node=el('div',{class:'scene-dial breakdown qos-types'},ring.node,
    el('div',{class:'scene-info'},rows.map(row=>row.node),note));
  let last;
  function update(metrics,base){
    const values=serviceTypes.map(([k])=>metrics?.[k]-(base?base[k]:0));
    const valid=values.map(v=>Number.isFinite(v)&&v>=0);
    const data=values.map((v,i)=>valid[i]?v:0);
    const total=data.reduce((sum,v)=>sum+v,0);
    if(!last || data.some((v,i)=>v!==last[i]))ring.update(data);
    last=data;
    [value.textContent,unit.textContent]=amount(total).split(' ');
    rows.forEach(({node,bytes,share},i)=>{
      node.hidden=!valid[i];
      const pct=total?data[i]*100/total:0;
      bytes.textContent=amount(data[i]);
      share.textContent=!total?'—':pct>0&&pct<.1?'<0.1%':pct>99.9&&pct<100?'>99.9%':pct.toFixed(1)+'%';
    });
    node.hidden=!valid.some(Boolean);
    note.textContent=total?'按端口和包长估算，仅统计蜂窝硬件流量。':'当前统计区间暂无已分类流量。';
  }
  return {node,update,stale(){note.textContent='更新失败，显示上次读数。';}};
}

export function qosPage(details,{call,apply,clients=[],refreshNotices}) {
  const page=settingsPage();
  page.classList.add('acceleration-page','smart-qos');
  let revision=0,pending=false,base=null,shown=null,timer=null,polling=false;
  function schedule(){
    if(timer===null && !polling && shown?.available && shown.enabled===true)
      timer=setTimeout(refreshLive,5000);
  }
  let blocked=false;
  function markStale(){
    blocked=true;
    for(const input of page.querySelectorAll('button:not([data-key="refresh"]),select'))input.disabled=true;
    traffic.stale();
    for(const selector of ['.acceleration-copy small','.game-heading small','.qos-live>strong']){
      const label=page.querySelector(selector);
      if(label)label.textContent='更新失败，显示上次读数';
    }
  }
  const traffic=classification();
  async function run(control,work) {
    if(pending)return;
    revision++;
    pending=true;
    try {await apply(control,null,work);} finally {pending=false;}
  }
  function draw(raw,error) {
    const q=liveData(raw);
    if(timer!==null){clearTimeout(timer);timer=null;}
    if(outdated(q) || !q?.enabled || q.profile!==shown?.profile || q.peer!==shown?.peer)base=null;
    blocked=outdated(q);
    shown=q;
    schedule();
    const last=page.querySelector('button:focus')?.dataset.key;
    const wasEnabled=page.querySelector('.smart-modes');
    const refresh=button('刷新状态',e=>run(e.currentTarget,async()=>{try{draw(await call('hnat_qos',{}));}catch(err){markStale();throw err;}}),{icon:'refresh-cw'});
    refresh.dataset.key='refresh';
    if(q?.available!==true || typeof q.enabled!=='boolean'){
      page.replaceChildren(pageMessage('无法读取硬件队列',error||'当前驱动或账户不支持智能网络中心。',{action:refresh}));
      return;
    }
    const smart=capable(q);
    const save=(control,enabled,id=q.profile,peer=q.peer)=>run(control,async()=>{
      if(blocked || !page.contains(control))return;
      if (control.matches('[role="switch"]')) control.setAttribute('aria-checked',String(enabled));
      const change={mode:enabled?'on':'off',expected:q.enabled?'on':'off',
        ...(smart?{profile:id,expected_profile:q.profile}:{}),...(q.peer?{peer,expected_peer:q.peer}:{})};
      try {
        const result=await applyPolicy(call,change);
        base=null;
        draw(result);
        if(id==='2' && q.profile!==id && result.enabled && result.profile===id)void refreshNotices?.();
      } catch(err) {
        try {draw(await call('hnat_qos',{}));} catch {draw(null,err.message);}
        throw err;
      }
    });
    const toggle=el('button',{type:'button',class:'ios-switch',role:'switch','data-key':'toggle',
      disabled:blocked||!supports('hnat_qos_save'),'aria-label':'智能网络中心','aria-checked':String(q.enabled),
      onclick:e=>save(e.currentTarget,!q.enabled)},el('span',{class:'switch-track','aria-hidden':'true'},el('span')));
    const state=schedulingState(q);
    const options=profiles.map(([title,glyph,desc],i)=>{
      const id=String(i), selected=q.profile===id;
      const choice=smart&&q.enabled&&supports('hnat_qos_save');
      return el(choice?'button':'div',choice?{type:'button',class:'smart-item',disabled:blocked,'data-key':'p'+id,
        'aria-pressed':String(selected),onclick:e=>{if(!selected)void save(e.currentTarget,true,id);}}:{class:'smart-item'},
        el('span',{class:'setting-symbol'},icon('qos-'+glyph)),
        el('span',{class:'smart-copy'},el('strong',{},title),el('small',{},desc)),
        choice&&selected?icon('check'):null);
    });
    const modes=smart?(q.enabled?card('调度模式',el('div',{class:'smart-modes',role:'group','aria-label':'调度模式'},options),hint(blocked?'数据已过期，请刷新后调整策略。':q.active?'选择后立即应用，无需重启。已有连接可能在重新分类后切换队列。':'当前仅保存策略，硬件流卸载就绪后开始调度。')):null):
      card('调度模式',el('div',{class:'smart-legacy'},el('strong',{},'当前固件支持基础调度'),
        hint('按数据包的 DSCP 标记分配队列。切换智能模式需要更新驱动。')),
        el('details',{class:'smart-preview',open:!!page.querySelector('.smart-preview[open]')},
          el('summary',{},el('span',{},'预览四种智能模式')),el('div',{class:'smart-modes'},options)));
    const measure=button(base?'查看累计':'开始测量',e=>run(e.currentTarget,async()=>{
      let next;
      try{next=await call('hnat_qos',{});}catch(err){markStale();throw err;}
      base=base?null:liveData(next)?.metrics;
      draw(next);
    }));
    measure.disabled=blocked;
    measure.dataset.key='measure';
    let device=null;
    if(supports('hnat_qos_save') && q.peer && q.enabled && q.profile!=='1'){
      const names={auto:'自动识别'};
      for(const c of clients){
        const mac=String(c.mac||'').toLowerCase();
        if(/^[0-9a-f][02468ace](:[0-9a-f]{2}){5}$/.test(mac) && mac!=='00:00:00:00:00:00')
          names[mac]=(c.name||c.hostname||c.ip||'设备')+' · '+mac;
      }
      if(!names[q.peer])names[q.peer]=q.peer+' · 未在列表中';
      const pick=select('peer',names,q.peer);
      pick.disabled=blocked;
      pick.onchange=()=>save(pick,true,q.profile,pick.value);
      device=card(null,el('div',{class:'qos-preferred settings-form'},field('优先设备',pick),
        hint('智能均衡下，优先设备的交互和已识别的影音流量共享优先额度。大文件按普通流量调度。')));
    }
    traffic.update(q.metrics,base);
    const header=card(null,accelerationHeader('traffic-priority','智能网络中心',state,toggle),
      el('div',{class:'smart-status'},el('span',{},'调度策略'),el('strong',{},mode(q)),refresh));
    const summary=card(null,el('div',{class:'smart-total'},
      el('strong',{},base?'流量分类 · 本次测量':'流量分类 · 启动以来'),measure),traffic.node,
      hint('当前驱动未提供流量分类数据。'));
    summary.classList.add('traffic-summary');
    page.replaceChildren(header,...[q.enabled?summary:null,gamePanel(q,base),modes,device,feedback(q,base)].filter(Boolean));
    if (!wasEnabled && smart && q.enabled) page.querySelector('.smart-modes')?.classList.add('smart-enter');
    if(last) Array.from(page.querySelectorAll('[data-key]')).find(n=>n.dataset.key===last)?.focus({preventScroll:true});
  }
  draw(details?.data,details?.error);
  async function refreshLive(){
    timer=null;
    if(!page.isConnected)return;
    if(pending || document.hidden){schedule();return;}
    polling=true;
    try {
      const old=page.firstChild,started=revision;
      try {
        const next=liveData(await call('hnat_qos',{}));
        if(page.isConnected && !pending && revision===started && page.firstChild===old){
          if((blocked&&!outdated(next))||outdated(shown)!==outdated(next)||!!shown.metrics!==!!next.metrics||JSON.stringify(shown.bindings)!==JSON.stringify(next.bindings)||['available','active','enabled','profile','peer'].some(k=>shown[k]!==next[k])){
            if(!page.querySelector('.qos-preferred :focus'))draw(next);
            else markStale();
          }else{
            if(base && serviceTypes.some(([k])=>next.metrics?.[k]<base[k])){
              base=null;
              draw(next);
              return;
            }
            traffic.update(next.metrics,base);
            const panel=page.querySelector('.game-panel')?.closest('.card');
            if(panel && next.enabled)panel.replaceWith(gamePanel(next,base));
            const live=page.querySelector('.qos-live')?.closest('.card');
            const nextLive=feedback(next,base);
            if(Boolean(live)!==Boolean(nextLive)){draw(next);return;}
            if(live)live.replaceWith(nextLive);
            const detail=page.querySelector('.acceleration-copy small');
            if(detail)detail.textContent=schedulingState(next);
          }
        }
      } catch {
        if(revision===started && page.firstChild===old && !pending)markStale();
      }
    } finally {
      polling=false;
      if(page.isConnected)schedule();
    }
  }
  return page;
}

function amount(n) {
    if (!Number.isFinite(n) || n<0) return '—';
    const units=['B','KiB','MiB','GiB','TiB','PiB'];
    let i=0;
    while (n>=1024 && i<units.length-1) { n/=1024; i++; }
    return n.toLocaleString('zh-CN',{maximumFractionDigits:2})+' '+units[i];
}

function counter(n,unit=''){
  return Number.isSafeInteger(n)&&n>=0 ? n.toLocaleString('zh-CN')+unit : '—';
}

function hardwareCounters(data, live) {
  const m=data.metrics || {};
  const pair=(prefix,label)=>[label,amount(m[prefix+'_up'])+' / '+amount(m[prefix+'_down'])];
  const traffic=[['v4','IPv4'],['v6','IPv6'],['band2','2.4 GHz'],['band5','5 GHz'],['band6','6 GHz']]
    .filter(([key])=>m[key+'_up']!=null || m[key+'_down']!=null)
    .map(([key,label])=>pair(key,label));
  const moves=[['queue_moves','触发重新分队'],['queue_deferred','等待下一次采样确认']]
    .filter(([key])=>m[key]!=null).map(([key,label])=>[label,counter(m[key],' 次')]);
  const faults=[['recoveries','无线恢复尝试'],['rebuilds','终端状态重建请求'],['failures','无线恢复失败'],
    ['tx_busy','基带发送队列忙'],['dma_fail','DMA 映射失败'],['length_events','报文长度异常'],['fallbacks','长度异常回退']]
    .filter(([key])=>m[key]!=null).map(([key,label])=>[label,counter(m[key],' 次')]);
  const usb=[];
  if (data.usb_attached ?? (data.usb_flowtable!=null || m.usb_binds!=null)) {
    const state=data.usb_carrier===false?'等待连接':data.usb_carrier!==true?'连接状态未知':
      !live?'卸载状态未知':live!=='hardware'?'硬件卸载未开启':
      data.usb_flowtable==null?'流表状态未知':data.usb_flowtable?'已接入硬件流表':'未接入硬件流表';
    const bytes=key=>amount(m[key]).replace(' ','\u00a0');
    const count=(key,unit=' 包')=>Number.isFinite(m[key])?m[key].toLocaleString('zh-CN')+unit:'—';
    usb.push(
      ['USB 连接',[typeof data.usb_protocol==='string'?data.usb_protocol.toUpperCase():null,state].filter(Boolean).join(' · ')],
      ['发送队列',data.usb_egress_qos==null?'—':data.usb_egress_qos?'CAKE':'默认队列'],
      ['蜂窝上行 / 下行',bytes('usb_cell_up')+' / '+bytes('usb_cell_down')],
      ['有线上行 / 下行',bytes('usb_wired_up')+' / '+bytes('usb_wired_down')],
      ['接口接收 / 发送',bytes('usb_rx_bytes')+' / '+bytes('usb_tx_bytes')],
      ['PPE0 上行注入 / 绑定',count('usb_inject')+' / '+count('usb_up_binds',' 次')],
      ['上行忙回退 / 注入失败',count('usb_inject_busy',' 次')+' / '+count('usb_inject_err')]);
    for (const [key,label,ppe] of [['usb','蜂窝','PPE1'],['usb_wired','有线','PPE0']]) {
      usb.push([label+'下行 · '+ppe+' 绑定',count(key+'_binds',' 次')],
        [label+'提交网桥 / 丢弃',count(key+'_sent')+' / '+count(key+'_drops')]);
    }
    for (const [key,label] of [
      ['usb_inject_lock_busy','发送锁忙回退'],['usb_inject_queue_busy','发送队列不可用'],
      ['usb_inject_ring_busy','发送描述符不足'],['usb_inject_retry_ok','重试注入成功'],
      ['usb_miss_drop','上行回退丢弃'],['usb_tuple_miss','蜂窝回包匹配失败'],
      ['usb_tag_miss','内部标签不匹配'],['usb_parse_miss','报文头解析失败'],
      ['usb_mac_miss','MAC 地址不匹配'],['usb_l4_miss','五元组不匹配'],
      ['usb_bad_path','网桥路径或长度异常'],['usb_no_return','未收到回包的绑定']
    ]) {
      if (m[key]>0) usb.push([label,count(key,' 次')]);
    }
  }
  const section=(title,rows,note)=>rows.length
    ? el('section',{},el('h3',{},title),statusList(rows),note?hint(note):null) : null;
  return el('div',{class:'acceleration-stats-body'},
    section('队列调整 · 启动以来',moves,
      '流量特征改变时，系统会先观察部分连接。等待确认的次数不代表丢包，也不代表最终换了队列。'),
    section('蜂窝硬件转发 · 上行 / 下行',traffic,
      '按协议和无线频段分别统计，同一流量会出现在两个维度。引擎就绪仅表示可用，测速前后刷新可对比累计流量。'),
    section('USB 转发',usb,'蜂窝和有线仅统计硬件转发，接口流量含软件转发。忙时回退不等于丢包，提交网桥不代表电脑已收到。'),
    section('恢复与异常记录',faults));
}

export function accelerationStats(data, open, live) {
  if (data?.available!==true) return null;
  if (outdated(data)) return card(null,hint('转发统计已过期，请刷新状态。'));
  const links=[
    ['wed_rx','2.4 / 5 GHz 接收引擎','已就绪','未启用'],
    ['wed_rx_hif2','6 GHz 接收引擎','已就绪','未启用']
  ].filter(([key])=>data[key]!=null).map(([key,name,on,off])=>[name,data[key]===true?on:data[key]===false?off:'未知']);
  const paths=[
    ['cellular','蜂窝网络出口'],['wifi','Wi-Fi 出口'],['wired','有线网络出口'],
    ['wifi_to_cellular','Wi-Fi → 蜂窝'],['cellular_to_wifi','蜂窝 → Wi-Fi'],
    ['modem_priority_packets','基带优先发送']
  ].filter(([key])=>data.paths?.[key]!=null)
    .map(([key, label])=>[label,counter(data.paths[key],key==='modem_priority_packets'?' 包':' 次')]);
  const queues=data.bindings ? [['priority','高优先级'],['normal','普通'],['bulk','后台']]
    .map(([key,label])=>[label,counter(data.bindings[key])]) : [];
  return card(null,
    el('details',{class:'acceleration-stats',open},
      el('summary',{},el('span',{},'转发状态与队列统计')),
      el('div',{class:'acceleration-stats-body'},
        statusList([['驱动',data.backend],['生效范围',data.scope],...links]),
        hardwareCounters(data,live),
        paths.length?el('section',{},el('h3',{},'流量绑定'),statusList(paths)):null,
        queues.length?el('section',{},el('h3',{},'队列分配'),statusList(queues)):null,
        paths.length||queues.length?hint('数据自本次启动累计，硬件计数更新有延迟。连接重新绑定会再次计入次数。'):null)));
}

export function schedulingState(q){
  if(q?.stale===true || q?.metrics?.stale===true)return '数据已过期';
  if(q?.available===false)return '不可用';
  if(q?.enabled===false)return '已关闭';
  if(q?.enabled!==true)return '状态未知';
  if(q.metrics?.queue_fault)return '硬件队列回读异常';
  if(typeof q.active!=='boolean')return '状态未知';
  if(q.active!==true)return '等待硬件流卸载';
  if(q.profile==='0' && Number.isSafeInteger(q.metrics?.game_flows) && q.metrics.game_flows>0)
    return q.interactive===true?'已识别游戏流量 · 交互保护中':'已识别游戏流量';
  if(q.profile==='0' && q.interactive===true)return '交互保护中';
  const count=q.metrics?.sampled??q.metrics?.handshake_samples;
  return Number.isSafeInteger(count) && count>0?'调度运行中':'已配置硬件卸载';
}
