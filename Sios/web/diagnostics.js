import {el,button,icon,statusList} from './ui.js';
import {routeName,connectionStatus} from './display.js';

const probes={local:'本机网络',ipv4:'IPv4 主目标',alternate:'IPv4 备用目标',ipv6:'IPv6',dns:'域名解析',https:'网页访问'};
const modes=[
  ['完整检测',Object.keys(probes),'检查路由器能否上网，连接是否稳定。'],
  ['延迟与丢包',['ipv4','alternate','ipv6'],'检查网络响应速度和稳定性，帮助排查卡顿。'],
  ['DNS 与网页',['dns','https'],'检查域名能否解析，以及能否安全打开网页。']
];
const labels={unreachable:'网络不可达',passed:'正常',no_reply:'无响应',no_answer:'域名未解析',tls_error:'安全连接失败',timeout:'检测超时',tool_error:'工具异常',http_error:'网页访问失败',busy:'检测忙',offline:'设备未响应',denied:'权限不足',session:'登录过期'};
const reduced=matchMedia('(prefers-reduced-motion: reduce)');

function issues(results){
  const list=[];
  const failed=id=>results[id]&&!results[id].passed;
  for(const [id,r] of Object.entries(results)){
    if(r.passed){
      if(r.loss_pct>0)list.push([probes[id]+' 丢包 '+r.loss_pct+'%','部分数据没有收到回复。暂停大流量下载后再测一次，比较空闲时的结果。']);
      continue;
    }
    if(['busy','offline','session','denied','tool_error'].includes(r.outcome)){
      const fixes={busy:'已有检测正在运行，请稍后重试。',offline:'请确认手机或电脑仍连接着这台路由器。',session:'请重新登录后再试。',denied:'请使用有检测权限的账号。'};
      const text=fixes[r.outcome]||'请稍后重试。若仍无法检测，请导出报告检查路由器的诊断工具。';
      const same=list.find(row=>row[1]===text);
      if(same)same[0]+='、'+probes[id];
      else list.push(['未能检测 '+probes[id],text]);
    }else if(r.outcome==='unreachable'&&id!=='local'){
      if(id==='alternate'&&results.ipv4?.outcome==='unreachable')continue;
      list.push(id==='ipv6'?['没有可用的 IPv6 路径','请检查运营商是否提供 IPv6，并确认已分配 IPv6 地址和默认路由。']:
        ['没有可用的 IPv4 路径','请检查上网线路是否已获取 IPv4 地址和默认网关。']);
    }else if(id==='local'){
      list.push(['路由器本机没有响应','请稍后重试。如果持续出现，请检查设备负载和系统日志。']);
    }else if(id==='dns'||r.outcome==='no_answer'){
      if(id==='dns'||!failed('dns'))list.push(['域名解析失败','路由器无法查到网站地址。请检查上网线路和 DNS 设置，再重新检测。']);
    }else if(id==='https'){
      list.push(r.outcome==='tls_error'?['无法建立安全连接','请检查路由器日期和时间是否准确，再检查代理和证书设置。']:
        [r.outcome==='timeout'?'测试网页访问超时':'测试网页无法打开','请尝试打开其他网站。若多个网站都打不开，请检查上网线路和代理规则。']);
    }else if(id==='ipv6'){
      list.push(['IPv6 目标未响应',(results.ipv4?.passed||results.alternate?.passed?'IPv4 仍可用。':'')+'如需 IPv6，请确认运营商已提供服务，并检查 IPv6 设置。']);
    }else {
      const both=['ipv4','alternate'].every(k=>failed(k)&&['no_reply','timeout'].includes(results[k].outcome));
      if(both&&id==='alternate')continue;
      list.push(both?['两个 IPv4 目标都未响应','请检查默认上网线路。若网页能正常打开，线路可能限制了探测请求。']:
        [probes[id]+'未响应','单个目标可能限制了探测请求。请稍后复测，并确认常用网站能否打开。']);
    }
  }
  return list;
}

function meter(){
  const ns='http://www.w3.org/2000/svg';
  const svg=document.createElementNS(ns,'svg');
  svg.setAttribute('viewBox','0 0 120 120');
  svg.setAttribute('aria-hidden','true');
  function circle(){
    const node=document.createElementNS(ns,'circle');
    for(const [key,value] of Object.entries({cx:60,cy:60,r:54,pathLength:100}))node.setAttribute(key,value);
    svg.append(node);
    return node;
  }
  circle();
  const arc=circle(),value=el('strong');
  const root=el('div',{class:'netcheck-meter',role:'progressbar','aria-label':'检测进度'},svg,value);
  let frame,shown=0;
  function draw(n){
    shown=n;
    arc.setAttribute('stroke-dashoffset',100-n);
    const label=Math.floor(n)+'%';
    if(value.textContent!==label)value.textContent=label;
  }
  function set(n,instant=false){
    cancelAnimationFrame(frame);
    root.setAttribute('aria-valuenow',n);
    if(instant||reduced.matches||document.hidden){draw(n);return;}
    const from=shown,start=performance.now();
    function tick(now){
      const t=Math.min(1,(now-start)/320);
      draw(t===1?n:from+(n-from)*(1-(1-t)**3));
      if(t<1)frame=requestAnimationFrame(tick);
    }
    frame=requestAnimationFrame(tick);
  }
  return {root,set};
}

import {supports} from './features.js';
export function diagnosticsPage(snapshot,info,{call,apply,outlet}){
  let running=false,stop=false,mode=0,results={},stamp='';
  const ring=meter(),symbol=el('div',{class:'netcheck-symbol','aria-hidden':'true'});
  const title=el('h1'),summary=el('p'),status=outlet();
  const advice=el('div',{class:'netcheck-advice'});
  const routes=el('div',{class:'netcheck-routes'});
  const choices=modes.map(([name],i)=>button(name,()=>{if(!running&&mode!==i){mode=i;reset();}}));
  const start=button('开始检测',()=>apply(start,status,execute),{primary:true});
  const cancel=button('停止检测',()=>{
    stop=true;cancel.disabled=true;title.textContent='正在停止检测';summary.textContent='当前请求结束后将停止。';
  });
  const download=button('导出报告',()=>{
    const lines=Object.entries(results).map(([id,r])=>[probes[id],r.loss_pct>0&&r.passed?'有丢包':labels[r.outcome]||'未知',
      r.loss_pct!=null?'丢包 '+r.loss_pct+'%':'',r.rtt_ms!=null?'平均 '+r.rtt_ms.toFixed(1)+' ms':'',
      r.max_ms!=null?'最高 '+r.max_ms.toFixed(1)+' ms':'',r.http_status?'HTTP '+r.http_status:''].filter(Boolean).join(' · '));
    const content=['Sios 网络诊断 · '+modes[mode][0],stamp,title.textContent,summary.textContent,...issues(results).map(row=>row.join('  ')),'',...lines].join('\n');
    const a=el('a',{href:URL.createObjectURL(new Blob([content],{type:'text/plain;charset=utf-8'})),download:'Sios-network-diagnosis.txt'});
    a.click();setTimeout(()=>URL.revokeObjectURL(a.href),1000);
  },{icon:'download'});
  const page=el('section',{class:'netcheck'},
    el('div',{class:'netcheck-main'},
      el('div',{class:'netcheck-visual'},symbol,ring.root),
      el('div',{class:'netcheck-copy','aria-live':'polite','aria-atomic':'true'},title,summary),
      el('div',{class:'netcheck-modes',role:'group','aria-label':'检测范围'},choices),
      advice,status,el('div',{class:'netcheck-actions'},download,start,cancel)),
    el('details',{class:'netcheck-details'},el('summary',{},'当前网络出口'),routes));
  function show(state,heading,detail){
    page.dataset.state=state;
    title.textContent=heading;summary.textContent=detail;
    ring.root.hidden=state!=='running';symbol.hidden=!ring.root.hidden;
    symbol.replaceChildren(state==='ok'?icon('check'):state==='warning'?el('strong',{},'!'):icon('activity'));
    choices.forEach((item,i)=>{item.disabled=running;item.setAttribute('aria-pressed',String(mode===i));});
    cancel.hidden=!running;cancel.disabled=stop;
    start.hidden=running;start.disabled=running||!info.allowed;
    start.textContent=state==='idle'?'开始检测':'重新检测';
    download.hidden=running||!Object.keys(results).length;
  }
  function reset(){
    results={};stop=false;
    advice.replaceChildren();status.textContent='';
    show('idle','网络诊断',info.allowed?modes[mode][2]:'当前账号没有检测权限，请使用管理员账号登录。');
  }
  function conclude(){
    const problems=issues(results);
    if(problems.length){
      const incomplete=problems.every(([name])=>name.startsWith('未能检测'));
      show('warning',incomplete?'检测未完成':problems.length===1?problems[0][0]:'发现 '+problems.length+' 处异常',
        problems.length===1?problems[0][1]:'请按下方建议排查，再重新检测。');
      if(problems.length>1)advice.replaceChildren(...problems.map(([name,tip])=>el('div',{},el('strong',{},name),el('p',{},tip))));
      return;
    }
    const rtts=['ipv4','alternate','ipv6'].map(id=>results[id]?.rtt_ms).filter(Number.isFinite);
    const quality=rtts.length?'外网平均延迟 '+Math.round(rtts.reduce((a,b)=>a+b,0)/rtts.length)+' ms。':'';
    show('ok',['网络连接正常','连通性检测通过','网页访问正常'][mode],
      mode===2?'域名解析和测试网页访问均正常。':(mode===0?'域名解析和网页访问正常。':'')+quality+'本次未检测到丢包。');
    for(let i=0;i<12;i++)symbol.append(el('b'));
  }
  async function execute(){
    running=true;stop=false;results={};advice.replaceChildren();
    const ids=modes[mode][1];stamp=new Date().toLocaleString();
    ring.set(0,true);
    show('running','正在检测网络','检测由路由器发起，通常在半分钟内完成。');
    try{
      for(const id of ids){
        if(stop||!page.isConnected)break;
        let r;
        try{r=await call('diagnostic_run',{id});}
        catch(err){r={passed:false,outcome:labels[err.code]?err.code:'tool_error'};}
        if(stop||!page.isConnected)break;
        results[id]=typeof r?.passed==='boolean'?r:{passed:false,outcome:'tool_error'};
        ring.set(Math.round(Object.keys(results).length/ids.length*100));
        if(['offline','session','busy','denied'].includes(results[id].outcome))break;
      }
      if(!stop&&!reduced.matches&&!document.hidden)await new Promise(done=>setTimeout(done,450));
    }finally{
      running=false;
      if(stop||!page.isConnected)show('stopped','检测已停止','本次检测未完成，请重新检测。');
      else conclude();
    }
  }
  page.updateDiagnosis=(data,tools)=>{
    info={...tools,allowed:tools?.allowed===true&&supports('diagnostic_run')};
    const port=data?.uplink||{},path=f=>data?.routes?.[f]?routeName(data.routes[f]):'未知';
    routes.replaceChildren(statusList([['有线网口',port.carrier===true?'已接网线':port.carrier===false?'未接网线':'未知'],['蜂窝连接',connectionStatus(data,'cellular').label],['IPv4 默认出口',path('ipv4')],['IPv6 默认出口',path('ipv6')]]));
    start.disabled=running||!info.allowed;
  };
  page.updateDiagnosis(snapshot,info);reset();return page;
}
