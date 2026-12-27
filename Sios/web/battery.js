import {button,card,el,field,hint,icon,select,settingRow,settingsPage,statusList} from './ui.js';
import {supports,feature} from './features.js';

const modes={manual:'手动',ups:'车载 / UPS',daily:'每日定时'};
export const powerPath=()=>feature('photonicat')?'system/photonicat':'system/battery';
const title=()=>feature('photonicat')?'光影猫管理':'电池与供电';
const source=p=>p.external?'外部供电':'电池供电';
const valid=p=>p && !p.stale && p.available!==false && Number.isFinite(p.percent) &&
  p.percent>=0 && p.percent<=100 && typeof p.external==='boolean';
export function batteryRow(p){
  return settingRow(title(),'#'+powerPath(),'pcat-power',valid(p)?Math.round(p.percent)+'%':'',
    valid(p)?[source(p),modes[p.mode]].filter(Boolean).join(' · '):'电量与供电状态');
}
const group=(name,title,...children)=>card(el('span',{class:'power-heading'},icon(name),title),...children);
const actionRow=(...nodes)=>el('div',{class:'form-buttons'},...nodes);
export function powerPage(details,{call,apply,confirm,render}){
  const p=details?.data?.power;
  const reload=button('重新读取',()=>render(true),{icon:'refresh-cw'});
  if(!valid(p))return settingsPage(card(title(),hint(details?.error||'未读到有效电量，请稍后重试。'),actionRow(reload)));
  const volts=v=>(v/1000).toFixed(2)+' V';
  const policy=p.mode==='ups'?'断电延时 '+p.minutes+' 分钟'+(p.armed===false?' · 等待来电开机':p.countdown!=null&&!p.external?' · 剩余 '+p.countdown+' 秒':''):
    p.mode==='daily'?p.start+' 开机，'+p.stop+' 关机':p.mode==='manual'?'已关闭自动开关机':null;
  const metrics=[['剩余电量',Math.round(p.percent)+'%'],['供电方式',source(p)]];
  for(const [key,label,format] of [['batteryMv','电池电压',volts],['supplyMv','输入电压',volts],
    ['boardC','主板温度',v=>v+' °C'],['capacity','电池容量',v=>v+' mAh'],
    ['reference','满电基准',v=>v?v+'%':'原厂估算']]){
    if(Number.isFinite(p[key]))metrics.push([label,format(p[key])]);
  }
  if(policy)metrics.push(['当前策略',policy]);
  const summary=group('pcat-charge','电源与电量',statusList(metrics,true),
    Number.isFinite(p.raw)?hint('电压估算的原始电量为 '+p.raw+'%。'+(p.external&&p.supplyMv<4700?'输入低于 4.7 V，可能触发停充保护。':'请通过机身指示灯确认充电状态。')):null,
    actionRow(reload));
  if(!supports('hardware_save')||!feature('battery_policy')||!p.revision||
     !Number.isInteger(p.capacity)||!Number.isInteger(p.reference))return settingsPage(summary);
  const status=el('p',{class:'form-status',role:'status'});
  const mode=select('mode',modes,modes[p.mode]?p.mode:'manual');
  const delay=el('input',{type:'number',min:1,max:600,value:p.minutes||10,required:true});
  const start=el('input',{type:'time',value:p.start||'07:00',required:true});
  const stop=el('input',{type:'time',value:p.stop||'23:00',required:true});
  const daily=el('div',{class:'pcat-time'},field('开机时间',start),field('关机时间',stop),hint('按设备本地时间执行。'));
  const ups=el('div',{},field('断电延时（分钟）',delay),hint('接入外部电源后可启用。由充电器自动开机后开始监测，来电会取消倒计时。'));
  const sync=()=>{daily.hidden=mode.value!=='daily';ups.hidden=mode.value!=='ups';};
  mode.addEventListener('change',sync);sync();
  const capacity=el('input',{type:'number',value:p.capacity,min:1000,max:20000,required:true});
  function save(label,detail,build,primary=false){
    const control=button(label,()=>apply(control,status,async()=>{
      const edit=build();
      if(!edit)return;
      if(!await confirm(label,detail,'确认保存',true))return;
      status.textContent=edit.action==='Full'?'正在采样，请保持外部供电，约需 10 秒。':'正在保存并核对设备状态…';
      const reply=await call('hardware_save',{section:'power',revision:p.revision,capacity:p.capacity,reference:p.reference,confirm:true,...edit});
      if(!reply?.ok||!reply.power)throw new Error('回读未确认，请重新读取。');
      await render(true);
    }),{primary});
    return control;
  }
  const strategy=save('保存电源策略','将替换现有开关机计划。设备可能按新策略自动关机。',()=>{
    if(mode.value==='ups'){
      if(!p.external)throw new Error('请接入外部电源后重新读取。');
      return delay.reportValidity()&&{action:'Ups',minutes:delay.valueAsNumber};
    }
    if(mode.value==='daily'){
      if(!start.reportValidity()||!stop.reportValidity())return;
      if(start.value===stop.value)throw new Error('开机与关机时间必须不同。');
      return {action:'Daily',start:start.value,stop:stop.value};
    }
    return {action:'Manual'};
  },true);
  const full=save('记录满电','请确认电池已经充满。设备将连续采样三次，按原始电量校准显示。',()=>({action:'Full'}));
  full.disabled=!(p.external&&p.supplyMv>=4700&&p.raw>=90);
  const screen=settingsPage(summary,
    group('pcat-schedule','开关机计划',el('div',{class:'settings-form'},field('电源模式',mode),ups,daily,actionRow(strategy))),
    group('pcat-calibrate','电池设置',el('div',{class:'settings-form'},field('额定容量（mAh）',capacity),
      hint('容量范围为 1000 至 20000 mAh。修改后需重新校准。'),
      hint('电池充满后，接通外部电源并确认原始读数达到 90%，再记录满电。'),
      actionRow(p.reference?save('恢复原厂估算','将删除当前满电校准记录。',()=>({action:'Reset'})):null,
        el('div',{class:'battery-save-actions'},full,save('保存容量','更改容量会重置满电基准。',()=>capacity.reportValidity()&&{action:'Capacity',mah:capacity.valueAsNumber},true))))),status);
  screen.dataset.operation='power';
  return screen;
}

export function headerBattery(){
  const number=el('span',{class:'cell-number'});
  const body=el('span',{class:'cell-body'},el('span',{class:'cell-fill'}),number,el('span',{class:'cell-plug','aria-hidden':'true'}));
  const node=el('a',{class:'pcat-cell',href:'#'+powerPath(),hidden:true},body,el('span',{class:'cell-tip'}));
  node.refresh=(power,stale)=>{
    const n=power?.percent;
    node.hidden=!!stale||!valid(power);
    if(node.hidden)return;
    const level=Math.round(n);
    node.style.setProperty('--level',level+'%');
    node.dataset.state=power.external?'plug':level<=20?'low':'normal';
    number.textContent=String(level);
    node.title=title()+' · '+number.textContent+'% · '+source(power);
    node.setAttribute('aria-label',node.title);
  };
  return node;
}
