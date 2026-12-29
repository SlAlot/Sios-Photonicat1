import {supports} from './features.js';
import {profiles,applyPolicy,outdated,schedulingState} from './hnat-qos.js';
import {bytes} from './display.js';
import {button,icon,el,card,field,formSection,hint,select,settingsPage} from './ui.js';

const mbps=k=>Number.isFinite(k)?(k/1000).toLocaleString('zh-CN',{maximumFractionDigits:3})+' Mbps':'未确认';
const uplinkName=id=>id==='wan'?'有线 WAN':'蜂窝 · '+id;
const offload='如需固定限速，请先在硬件加速中关闭软件和硬件流量卸载。';
const count=v=>Number.isFinite(v)?v.toLocaleString('zh-CN'):'—';
const panel=(name,...items)=>el('section',{class:'group sq-panel '+name},items);
const link=(title,href)=>el('a',{href,class:'sq-link'},title,icon('chevron-right'));
const title=(name,glyph)=>el('h2',{},icon(glyph),name);
const row=(...items)=>el('div',{class:'sq-row'},items);
const metrics=pairs=>el('dl',{class:'sq-metrics'},pairs.map(([k,v])=>el('div',{},el('dt',{},k),el('dd',{},v))));

function hardware(data,{call,apply,refresh}){
  let q=data.hnat_qos;
  const state=el('span',{class:'sq-state',role:'status'});
  const desc=hint('');
  const totals=el('div',{class:'sq-totals'});
  const choices=profiles.map(([name],i)=>el('button',{type:'button',disabled:!supports('hnat_qos_save'),onclick:e=>change(e.currentTarget,String(i))},name));
  const modes=el('div',{class:'sq-modes',role:'group','aria-label':'调度模式'},choices);
  const reload=button('刷新',()=>refresh(),{icon:'refresh-cw'});
  const paint=()=>{
    const fresh=q?.available===true && !outdated(q) && !data.hnat_qos_error;
    state.textContent=outdated(q)?'数据已过期':fresh?schedulingState(q):'状态未知';
    state.dataset.active=String(fresh && q.enabled===true && q.active===true && !q.metrics?.queue_fault);
    modes.hidden=!fresh || q.enabled!==true || !profiles[q.profile];
    choices.forEach((item,i)=>item.setAttribute('aria-pressed',String(String(i)===q?.profile)));
    desc.textContent=data.hnat_qos_error||(!fresh?'无法读取硬件队列，请稍后刷新。':
      !q.enabled?'在智能网络中心开启调度后，即可选择模式。':
      profiles[q.profile]?.[2]||'当前设备使用基础调度。');
    const b=fresh && q.bindings;
    if(!b || ![b.priority,b.normal,b.bulk].every(n=>Number.isSafeInteger(n)&&n>=0)){totals.replaceChildren(hint('暂时无法读取绑定次数。'));return;}
    const values=[b.priority,b.normal,b.bulk];
    const sum=values.reduce((a,v)=>a+v,0);
    const track=el('div',{class:'sq-track','aria-hidden':'true'},values.map(v=>{
      const part=el('span');part.style.flexGrow=String(v);return part;
    }));
    totals.replaceChildren(metrics(['高优先级','普通','后台'].map((name,i)=>[name,count(values[i])])),track,
      hint(sum?'累计 '+count(sum)+' 次流绑定，同一连接可能多次绑定。':'暂无流绑定记录。'));
  };
  async function change(control,id){
    if(modes.hidden||id===q.profile||modes.hasAttribute('aria-busy'))return;
    modes.setAttribute('aria-busy','true');
    reload.disabled=true;
    try {
      await apply(control,null,async()=>{
        try{
          const result=await applyPolicy(call,{mode:'on',expected:'on',profile:id,expected_profile:q.profile,
            ...(q.peer?{peer:q.peer,expected_peer:q.peer}:{})});
          q=result;
        }catch(error){
          try{q=await call('hnat_qos',{});}catch{q=null;}
          throw error;
        }finally{paint();}
      });
    }finally{modes.removeAttribute('aria-busy');reload.disabled=false;}
  }
  paint();
  return el('div',{class:'sq-top'},
    panel('sq-policy',row(title('硬件调度','traffic-priority'),state),modes,el('div',{},desc),
      link('智能网络中心','#internet/acceleration/qos')),
    panel('sq-summary',row(title('队列绑定次数','activity'),reload),totals));
}

function direction(label,q,missing){
  if(!q)return el('div',{class:'sq-dir sq-empty'},el('strong',{},label),hint(missing));
  return el('div',{class:'sq-dir'},
    row(el('strong',{},label),el('span',{},(q.device||'—')+' · '+(typeof q.kind==='string'?q.kind.toUpperCase():'—'))),
    metrics([['带宽上限',q.unlimited?'不限速':mbps(q.rate)],['峰值延迟',Number.isFinite(q.peakUs)?count(q.peakUs/1000)+' ms':'—'],
      ['等待发送',count(q.queued)+' 包 · '+bytes(q.backlog)],
      ['已发送包数',count(q.packets)],['队列丢包',count(q.drops)],['ECN 标记',count(q.marks)]]));
}

function line({id,device,queues:q}){
  return panel('sq-line',row(title(id==='wan'?'有线 WAN':'蜂窝网络',id==='wan'?'globe':'cellular'),
    el('span',{},id==='wan'?device:id)),
    direction('上行',q?.up,'暂时无法读取上行队列。'),
    direction('下行',q?.down,q?.ingress===false?'未启用下行整形，暂无队列数据。':'暂时无法核对下行队列。'));
}

export function sqmPage(data,route,form,actions){
  const acceleration=link('硬件加速','#internet/acceleration');
  const page=(...items)=>{
    const screen=settingsPage(supports('hnat_qos')&&(data.hnat_qos?.available||data.hnat_qos_error)?hardware(data,actions):null,items);
    screen.classList.add('sq-page');
    return screen;
  };
  if(!data.supported)return page(panel('sq-shape',title('固定带宽整形 · CAKE','sliders-horizontal'),
    hint(data.reason||'未取得兼容的 SQM 服务。'),acceleration));
  const lines=data.lines||[],available=!data.accelerated&&lines.length>0;
  const blocked=data.accelerated?offload:!lines.length?'暂无可单独整形的在线上联。':'';
  if(route.base==='internet/sqm/setup'){
    if(!available&&!data.enabled)return settingsPage(card('暂时不能启用',hint(blocked),acceleration));
    const enabled=select('enabled',{'false':'暂停','true':'启用'},String(data.configured?data.enabled:true));
    const choices=Object.fromEntries(lines.map(r=>[r.id,uplinkName(r.id)+' · '+r.device]));
    if(data.configured&&!choices[data.uplink])choices[data.uplink]=uplinkName(data.uplink)+' · 未就绪';
    const selectLine=select('uplink',choices,data.uplink||lines[0]?.id||'');
    const speed=(name,k)=>el('input',{type:'number',name,min:'0.001',max:'10000',step:'0.001',inputmode:'decimal',required:true,value:Number.isFinite(k)?String(k/1000):'',placeholder:'Mbps'});
    const down=speed('download',data.download),up=speed('upload',data.upload);
    const limits=formSection('带宽上限','固定速率，适合带宽较稳定的线路。',field('上联接口',selectLine),el('div',{class:'sqm-rates'},field('下行（Mbps）',down),field('上行（Mbps）',up)));
    const suggest=button('按当前数值预留 5%',()=>{
      if(!down.reportValidity()||!up.reportValidity())return;
      for(const input of [down,up]){
        input.value=String(Math.max(1,Math.floor(input.valueAsNumber*950))/1000);
        input.dispatchEvent(new Event('input',{bubbles:true}));
      }
      suggest.disabled=true;
    });
    for(const input of [down,up])input.addEventListener('input',()=>{suggest.disabled=false;});
    limits.append(hint('可直接填写上限，或填入稳定实测速率后预留余量。应用前请核对上下行数值。'),suggest);
    const formNode=form('sqm',data,[formSection('CAKE 队列',blocked||null,field('队列管理',enabled)),limits],()=>enabled.value==='true'?{enabled:true,device:lines.find(r=>r.id===selectLine.value)?.device||'',download:String(Math.round(down.valueAsNumber*1000)),upload:String(Math.round(up.valueAsNumber*1000))}:{enabled:false},'#internet/sqm');
    const sync=()=>{const on=enabled.value==='true';limits.hidden=!on;for(const el of [selectLine,down,up])if(el.disabled===on)el.disabled=!on;
      selectLine.setCustomValidity(on&&(!available||!lines.some(r=>r.id===selectLine.value))?(blocked||'请选择在线上联。'):'');
      if(!data.configured)enabled.setCustomValidity(!on?'尚未创建队列。':'');};
    enabled.addEventListener('change',sync);selectLine.addEventListener('change',sync);formNode.addEventListener('draftchange',sync);sync();formNode.classList.add('sqm-editor');return settingsPage(card(null,formNode));
  }
  const live=data.live,matched=data.enabled&&live?.statefile&&live.download===data.download&&live.upload===data.upload&&lines.some(r=>r.id===data.uplink&&r.device===data.device)&&!data.accelerated;
  const kernel=matched?'已核对上下行':!data.configured?'尚未配置':!data.enabled&&live&&!live.statefile&&live.download==null&&live.upload==null?'已暂停':'未确认';
  const shaping=panel('sq-shape',
    row(title('固定带宽整形 · CAKE','sliders-horizontal'),el('span',{class:'sq-state','data-active':String(!!matched)},kernel)),
    data.configured?metrics([['上联接口',uplinkName(data.uplink)+' · '+data.device],
      ['下行设定 / 实际',mbps(data.download)+' / '+mbps(live?.download)],
      ['上行设定 / 实际',mbps(data.upload)+' / '+mbps(live?.upload)]]):null,
    row(hint(blocked||'适合带宽稳定的线路，可分别设置上行和下行速率。'),
      data.accelerated?acceleration:null,
      available||data.enabled?link(data.configured?'调整或暂停整形':'设置带宽','#internet/sqm/setup'):null));
  return page(shaping,lines.length?el('div',{class:'sq-lines'},
    el('h2',{},'软件队列'),lines.map(line),
    hint('仅统计经过软件队列的流量。计数从队列创建时开始，点击刷新获取最新数据。')):null);
}
