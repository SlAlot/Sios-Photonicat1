import {feature} from './features.js';
import {signalBars} from './signal-bars.js';
import {button,el,hint,icon,settingsPage} from './ui.js';
import {integratedProfile,carrierAggregation,carrierBandwidthLabel,carrierGroupLabel,labelValue,servingRadio} from './display.js';
import {freshNeighbors,neighborKey,cellBandLabel} from './home-neighbors.js';
import {patchReadings, rollingReading, readingMeter} from './readings.js';
import {observedCellLock,subscriptionInfo,unlockOperations} from './panel.js';
import {operationNotice} from './operation-notice.js';
import {networkLabel} from './network-label.js';

export const carrierStatusLabels={reading:'正在采集',stale:'载波数据已过期',reported:'未报告聚合',unavailable:'暂无载波数据'};

const indicators = [
  ['RSRP','参考信号功率','rsrp','dBm',-120,-75,[-85,-95,-105]],
  ['RSRQ','参考信号质量','rsrq','dB',-20,-3,[-10,-15,-17]],
  ['SINR','信干噪比','sinr','dB',-5,30,[20,10,0]],
  ['RSSI','接收信号强度','rssi','dBm',-100,-45,[-65,-75,-85]]
];
const qualityLevels=['优秀','良好','一般','较弱'];
const qualityIndex=(value,thresholds)=>thresholds.filter(limit=>value<limit).length;
const ratName = {LTE:'LTE',NR:'NR',NR_NSA:'NR'};
const carrierRole = {pcc:'主载波 · PCC',scc:'副载波 · SCC',unknown:'未标明角色'};
const timeOfDay = new Intl.DateTimeFormat('zh-CN',{hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false});
const channel = cell => cell?.channel ?? cell?.arfcn;
const band = cellBandLabel;
const reading = (value,unit) => Number.isFinite(value) ? `${value} ${unit}` : '—';
const width = value => Number.isFinite(value) && value > 0 ? `${value} MHz` : '—';
const rat = cell => ratName[cell?.rat] || labelValue(cell?.rat);
const sampleAt = cell => Number.isFinite(cell?.observedAtMs) && cell.observedAtMs > 0 && cell.observedAtMs <= 8.64e15 ? cell.observedAtMs : null;
const cellKey = cell => JSON.stringify([cell.rat,channel(cell),cell.pci,
  channel(cell)==null || cell.pci==null ? cell.cellId || cell.band : null]);
const order = (a,b) => Number(/^NR/.test(b.rat))-Number(/^NR/.test(a.rat)) ||
  (channel(a) ?? Infinity)-(channel(b) ?? Infinity) || (a.pci ?? Infinity)-(b.pci ?? Infinity) || cellKey(a).localeCompare(cellKey(b));

function uniqueCells(cells,key=cellKey) {
  const entries=new Map();
  for(const cell of cells)if(cell && !cell.stale && !entries.has(key(cell)))entries.set(key(cell),cell);
  return [...entries.values()].sort(order);
}

function metrics(cell) {
  return el('dl',{class:'signal-metrics'},indicators.map(([name,label,key,unit,min,max,thresholds])=>{
    const value=cell?.[key],valid=Number.isFinite(value);
    const quality=valid?qualityIndex(value,thresholds):null;
    const meter=valid
      ? readingMeter(el,{value:Math.max(min,Math.min(max,value)), min, max, label:name, className:'signal-meter'})
      : el('span',{class:'signal-meter-empty'});
    return el('div',{class:'signal-reading group','data-metric':key,'data-missing':!valid||null},
      el('dt',{},el('abbr',{title:label},name),
        el('span',{class:'signal-quality','data-quality':quality==null?'unknown':String(quality),title:valid?'参考等级':null},valid?qualityLevels[quality]:'未报告')),
      el('dd',{},el('span',{class:'signal-number'},rollingReading(el,valid?String(value):'—'),valid?el('small',{},unit):null),
        el('span',{class:'signal-scale'},
          meter,
          el('span',{class:'signal-scale-labels','aria-hidden':'true'},el('span',{},min),el('span',{},max)))));
  }));
}

function facts(cell) {
  return el('dl',{class:'signal-facts'},[
    ['PCI',labelValue(cell?.pci)],[cell?.rat==='LTE'?'EARFCN':'NR-ARFCN',labelValue(channel(cell))],
    ...(Number.isFinite(cell?.scsKHz)?[['子载波间隔',reading(cell.scsKHz,'kHz')]]:[]),['小区标识',labelValue(cell?.cellId)],['TAC',labelValue(cell?.tac)]
  ].map(([label,value])=>el('div',{},el('dt',{},label),el('dd',{},value))));
}

function parameters(cell,groups=[]) {
  const plmn=cell?.mcc!=null && cell?.mnc!=null ? `${cell.mcc} / ${cell.mnc}` : '—';
  return el('dl',{class:'signal-parameters'},[
    ['制式',cell?rat(cell):'—'],['下行带宽',width(cell?.dlBandwidthMHz)],
    ['上行带宽',width(cell?.ulBandwidthMHz)],['MCC / MNC',plmn],
    ['下行已配置总带宽',carrierBandwidthLabel(groups,'dl','configured') || '—'],
    ['上行已配置总带宽',carrierBandwidthLabel(groups,'ul','configured') || '—'],
    ['下行当前生效带宽',carrierBandwidthLabel(groups,'dl') || '—'],
    ['上行当前生效带宽',carrierBandwidthLabel(groups,'ul') || '—']
  ].map(([label,value])=>el('div',{},el('dt',{},label),el('dd',{dir:'auto'},value))));
}

function receiveRssi(cell) {
  const branches=cell?.receiveRssi?.branches;
  const available=Array.isArray(branches) && branches.length===4 && branches.some(Number.isFinite);
  return el('div',{class:'signal-receive',hidden:!available},available?[
    el('h4',{},'接收分支',el('small',{},'dBm')),
    el('dl',{},branches.map((value,index)=>el('div',{},
      el('dt',{},`RX${index}`),el('dd',{},rollingReading(el,Number.isFinite(value)?String(value):'—')))))
  ]:null);
}

// A single accessible table reflows to labeled rows on small screens. No cloned
// mobile DOM, horizontal scroll, or telemetry-driven recreation of action links.
function matrix(kind,label,columns,rows,descriptionId=null) {
  return el('table',{class:'signal-matrix signal-matrix-'+kind,role:'table','aria-label':label,'aria-describedby':descriptionId},
    el('thead',{role:'rowgroup'},el('tr',{role:'row'},columns.map(([name,key])=>el('th',{
      scope:'col',role:'columnheader','data-column':key,'data-reading-key':key
    },name)))),
    el('tbody',{role:'rowgroup'},rows.map(([key,values])=>el('tr',{'data-reading-key':key,role:'row'},
      values.map((value,i)=>el(i===0?'th':'td',{role:i===0?'rowheader':'cell',scope:i===0?'row':null,
        'data-column':columns[i][1],'data-reading-key':columns[i][1]},
        i>0 && columns[i][0]?el('span',{class:'signal-column-label','aria-hidden':'true'},columns[i][0]):null,
        value))))));
}

const primaryCol=['频段','band'],pciCol=['PCI','pci'],channelCol=['信道','channel'];
function bandValue(cell,generation) {
  const candidates=Array.isArray(cell.bandCandidates) && cell.bandCandidates.length ? cell.bandCandidates.join(' / ') : null;
  const technology = rat(cell) === 'NR' && generation === '5GA' ? 'NR · 5GA' : rat(cell);
  return el('span',{class:'signal-band-value'},
    el('strong',{},cell.band || candidates || '—'),el('small',{},technology));
}

function carrierList(report,generation) {
  const roleLabel = cell => {
    const label = carrierRole[cell.role];
    if (cell.role !== 'scc' || cell.configured !== true) return label;
    const status = cell.active === true ? '已激活' : cell.active === false ? '准备状态' : '激活状态未知';
    return `${label}（${status}）`;
  };
  const rows=report.groups.flatMap(({carriers})=>carriers.map(cell=>[
    JSON.stringify([cell.rat,channel(cell),cell.role,cell.pci,cell.band]),
    [bandValue(cell,generation),roleLabel(cell),labelValue(cell.pci),labelValue(channel(cell)),cell.dlConfigured===false?'未配置':width(cell.dlBandwidthMHz),
      cell.ulConfigured===false?'未配置':width(cell.ulBandwidthMHz)]
  ]));
  return el('div',{class:'cell-carriers signal-table-viewport'},rows.length
    ?matrix('carriers','已上报载波',[primaryCol,['角色','role'],pciCol,channelCol,['下行带宽','down'],['上行带宽','up']],rows)
    :hint({reading:'正在采集载波数据。',stale:'载波数据已过期，等待更新。',unavailable:'暂无载波数据。'}[report.state]));
}

function lockButton(cell, source, className, label, description, disabled) {
  const key=cell && neighborKey(cell);
  return key?el('button',{type:'button',class:'btn '+className,'data-cell-lock':key,'data-cell-source':source,
    'aria-label':description,disabled},source==='serving'?icon('lock'):null,label):null;
}

function cellIdentity(cell,tech) {
  const title=!cell?'暂无服务小区':cell.rat==='LTE'?'4G LTE':cell.role==='nsa'||cell.rat==='NR_NSA'?'5G NSA':cell.networkMode||tech||rat(cell);
  return el('div',{class:'signal-serving-identity'},el('span',{class:'signal-mark'},icon('cellular')),
    el('div',{class:'signal-serving-name'},el('strong',{},title),cell?el('span',{class:'signal-band'},band(cell)):null),
    cell?el('span',{class:'signal-camped'},'已驻留'):null);
}

function cellActions(cell,capabilities,disabled) {
  const supported=capabilities?.lockCell===true;
  return el('div',{class:'signal-serving-actions',hidden:!supported},
    supported?lockButton(cell,'serving','signal-current-lock','锁定当前小区',null,disabled):null,
    supported?el('a',{class:'btn signal-manual-lock',href:'#internet/cellular/locks?from=signal'},icon('square-pen'),'手动输入'):null);
}

function neighborList(data,capabilities,disabled) {
  const state=data?.neighborState;
  const supported=capabilities?.neighbors===true && data?.neighborsSupported!==false && state?.status!=='unsupported';
  const strength=cell=>Number.isFinite(cell.rsrp)?cell.rsrp:-Infinity;
  const rows=supported?uniqueCells(freshNeighbors(data).sort((a,b)=>strength(b)-strength(a)),cell=>neighborKey(cell) || cellKey(cell))
    .sort((a,b)=>strength(b)-strength(a)||order(a,b)):[];
  const list=rows.length?el('ul',{class:'signal-neighbor-list',role:'list',tabindex:0,'aria-label':'当前缓存中的邻区'},rows.map(cell=>{
    const key=neighborKey(cell);
    const level=Number.isFinite(cell.rsrp)?4-qualityIndex(cell.rsrp,indicators[0][6]):0;
    const displayBand = cellBandLabel(cell,data);
    const bandHint = {same_channel:'与模组已上报的载波同信道',
      matched_cell:'来自匹配小区的模组读数',channel_raster:'按下行载波信道栅格推断',
      sync_raster:'按 5G 同步信号栅格推断'}[cell.bandSource]
      || (displayBand !== cellBandLabel(cell) ? '参考同信道载波，邻区未直接上报频段'
        : cell.bandCandidates?.length > 1 ? '信道可对应多个频段' : null);
    const badge = el('span',{class:'signal-band',title:bandHint},displayBand);
    return el('li',{class:'signal-neighbor-card','data-reading-key':key || cellKey(cell)},
      el('div',{class:'signal-neighbor-cell'},el('span',{class:'signal-mark'},icon('cellular')),
        el('div',{},el('div',{class:'signal-serving-name'},el('strong',{},`PCI ${labelValue(cell.pci)}`),badge),
          el('span',{class:'signal-neighbor-meta'},`${cell.rat==='LTE'?'EARFCN':'NR-ARFCN'} ${labelValue(channel(cell))}`))),
      el('div',{class:'signal-neighbor-quality'},
        el('div',{class:'signal-neighbor-extra'},el('span',{},'RSRQ ',rollingReading(el,reading(cell.rsrq,'dB'))),
          Number.isFinite(cell.rssi)?el('span',{},'RSSI ',rollingReading(el,reading(cell.rssi,'dBm'))):null),
        signalBars(level),
        el('div',{class:'signal-neighbor-level'},el('strong',{title:'RSRP'},rollingReading(el,reading(cell.rsrp,'dBm'))),
          Number.isFinite(cell.sinr)?el('span',{class:'signal-neighbor-meta','data-reading':'sinr'},'SINR ',rollingReading(el,reading(cell.sinr,'dB'))):null)),
      capabilities.lockCell===true?lockButton(cell,'neighbor','signal-lock-link','锁定',
        ['锁定邻区',displayBand,'PCI '+cell.pci].filter(Boolean).join(' · '),disabled):null);
  })):null;
  const message=supported && (data?.stale || state?.stale || state?.status==='stale')?'邻区数据已过期，等待更新。'
    :supported && (state?.status==='pending' || (!state && data?.pending))?'正在采集邻区…':({disabled:'NR 邻区测量未开启。',empty:'模组本次未上报邻区。',unparsed:'暂未识别模组返回的邻区格式。',error:'邻区查询失败。'})[state?.status]||null;
  return {count:rows.length,node:el('div',{class:'group signal-neighbors','data-empty':!rows.length||null},
    list?list
      :el('div',{class:'signal-empty'},el('span',{class:'signal-empty-icon','aria-hidden':'true'},icon('cellular')),
        el('div',{},el('strong',{},'当前暂无邻区'),message?hint(message):null)))};
}

function scopeContent(rows,selected,tech) {
  const buttons=rows.map(cell=>{
    const key=cellKey(cell),name=`${rat(cell)} · ${band(cell)}`;
    const role=tech==='5G NSA' && cell.rat==='LTE'?'LTE 锚点':cell.roleKnown!==false && cell.role==='pcc'?'主服务小区':'服务小区';
    const discriminator=[cell.pci!=null?'PCI '+cell.pci:null,channel(cell)].filter(value=>value!=null).join(' · ');
    return el('button',{type:'button','aria-pressed':String(key===selected),'data-reading-key':key,
      'aria-label':[name,discriminator,role].filter(Boolean).join('，')},
      el('strong',{},name),el('small',{},discriminator ? `${role} · ${discriminator}` : role));
  });
  return el('div',{class:'cell-scopes signal-cell-options',role:'group','aria-label':'选择服务小区',hidden:rows.length<=1},buttons);
}

// This is a QModem display alias only. Keep sessionQos and lock inputs untouched.
function subscriptionPanel(data,expanded=false) {
  const {down,up,qci,fiveQi}=subscriptionInfo(data);
  const kind=data?.sessionQos?.kind || data?.subscription?.kind;
  const sa=data?.serving?.some?.(cell=>cell?.networkMode==='5G SA');
  const swrt=feature('swrt');
  const contract=data?.subscription;
  const dl=data?.qmodemCqiDl ?? (contract?.source==='AT+QNWCFG="nr5g_ambr"' ? contract.cqiDl : null);
  const alias=swrt && !data?.stale && !contract?.stale && !data?.subscriptionAmbiguous &&
    Number.isInteger(dl) && dl>=0 && dl<=15;
  const use5qi=!swrt && (fiveQi!=='未报告' || (qci==='未报告' && (kind==='Session-AMBR'||sa)));
  const value=use5qi?fiveQi:qci;
  const label=use5qi?'5QI':'QCI';
  const status={
    unsupported:'AT 查询未获支持',unparsed:'未识别回包格式',empty:'模组未上报',
    error:'查询失败',unbound:'未匹配数据会话',pending:'等待读取',
    qmiEmpty:`已查询，模组未返回 ${label}`,qmiTimeout:'QMI 查询超时',
    qmiError:'QMI 查询失败',qmiUnparsed:'未识别 QMI 回包格式',
    qmiInactive:'数据流未激活',qmiUnbound:'QMI 数据端口未绑定'
  };
  const rate=text=>text.replace(/(\d)([KM]bps)$/, '$1 $2');
  const detail=alias ? el('details',{open:expanded},
    el('summary',{title:'查看 QModem 下行字段说明'},String(dl)),
    el('small',{},'来源：QModem · CQI DL（下行）。QCI 仅为显示别名，不代表网络分配的 QoS 等级。')) : null;
  const fields=[
    ['下行签约速率',rate(down)],
    ['上行签约速率',rate(up)],
    [label,detail ?? (data?.stale?'等待读取':value!=='未报告'?value:swrt?'—':status[data?.qosState]||value)]
  ];
  return el('section',{class:'signal-subscription','aria-labelledby':'signal-subscription-title'},
    el('div',{class:'signal-section-head'},el('h2',{id:'signal-subscription-title'},'签约信息')),
    el('div',{class:'group signal-data-card'},
      el('dl',{class:'signal-parameters'},fields.map(([label,value])=>
        el('div',{},el('dt',{},label),el('dd',{dir:'auto'},value))))));
}

export function cellularSignal(initial,{call,apply,confirm,runPanel,readLockState,findLockCell}) {
  const modem=initial.modem, notice=operationNotice();
  const lockCapabilities={lockCell:true};
  const retention=lockRetention();
  let selected=null,current=initial,lockState=null,lockReads=0,lockBusy=false;
  const identity=el('div',{class:'signal-identity'}),provenance=el('div',{class:'signal-provenance'});
  const options=scopeContent([],null,null),metricsView=metrics(null);
  const factsView=facts(null),receiveView=receiveRssi(null),parametersView=parameters(null);
  const servingHeading=el('h2',{id:'signal-serving',tabindex:-1},'当前服务小区');
  const servingRole=el('span',{class:'signal-band',hidden:true});
  const servingIdentity=el('div',{class:'signal-serving-identity'}),servingActions=el('div',{class:'signal-serving-actions'});
  const toolButton=(label,glyph,onClick)=>el('button',{class:'btn',type:'button',title:label,'aria-label':label,onclick:onClick},icon(glyph),label);
  const unlock=toolButton('解除小区锁定','lock-open',()=>mutate(unlock));
  unlock.hidden=true;
  const refresh=toolButton('刷新读数','refresh-cw',()=>apply(refresh,null,async()=>{
    const fresh=await call('cellular',{modem});
    if(screen.isConnected)paint(fresh);
    await refreshLock(true);
    if(!screen.isConnected)return;
    notice.show(fresh.radio?.stale?'warning':'success',fresh.radio?.stale?'等待读数更新':'读数已刷新');
  }));
  const hero=el('header',{class:'signal-hero'},identity,provenance,
    el('div',{class:'signal-hero-actions'},unlock,refresh));
  const readings=el('section',{class:'signal-deck','aria-label':'蜂窝信号读数'},hero,options,metricsView);
  const serving=el('section',{class:'signal-inspector','aria-labelledby':'signal-serving'},
    el('div',{class:'signal-section-head'},servingHeading,servingRole),
    el('div',{class:'group signal-serving-card'},servingIdentity,factsView,receiveView,el('div',{class:'signal-serving-footer'},servingActions,retention.node)));

  const inventory=carrierList({groups:[],state:'unavailable'});
  const nearby=el('div',{class:'group signal-neighbors'});
  const neighborCount=el('span',{class:'signal-neighbor-count',hidden:true});
  const neighborHeading=el('h2',{id:'signal-neighborhood-title',tabindex:-1},'邻区列表');
  const nearbySection=el('section',{class:'signal-neighborhood','aria-labelledby':'signal-neighborhood-title'},
    el('div',{class:'signal-section-head'},neighborHeading,neighborCount),nearby);
  const carrierSummary=el('span',{class:'signal-carrier-summary',hidden:true});
  const inventoryCard=el('section',{class:'signal-inventory','aria-labelledby':'signal-inventory-title'},
    el('div',{class:'signal-section-head'},el('h2',{id:'signal-inventory-title'},'载波与聚合'),carrierSummary),
    el('div',{class:'group signal-data-card'},inventory));
  const parametersCard=el('section',{class:'signal-detail-panel','aria-labelledby':'signal-parameters-title'},
    el('div',{class:'signal-section-head'},el('h2',{id:'signal-parameters-title'},'完整小区参数')),
    el('div',{class:'group signal-data-card'},parametersView));
  const subscription=el('section');
  const cells=el('div',{class:'signal-cell-grid'},serving,nearbySection);
  const screen=settingsPage(readings,cells,inventoryCard,parametersCard,subscription);
  screen.classList.add('signal-workspace');
  screen.dataset.operation='locks:'+modem;
  screen.refreshAvailability=()=>{
    const wasFocused=document.activeElement===unlock;
    unlock.hidden=!Object.values(lockState?.groups || {}).some(group=>group.mode===1||group.mode===2);
    unlock.disabled=refresh.disabled=lockBusy;
    for (const action of screen.querySelectorAll('[data-cell-lock]')) action.disabled=lockBusy;
    if (wasFocused && unlock.hidden && !lockBusy) refresh.focus({preventScroll:true});
  };

  async function refreshLock(force=false) {
    const version=++lockReads;
    if (!current.capabilities?.lockCell) return;
    try {
      const state=await readLockState(modem,force);
      if (version===lockReads) {lockState=state;retention.update(state);}
    } catch (error) {
      if (version===lockReads) lockState=null;
      if (force) throw error;
    } finally {
      if (version===lockReads && !lockBusy) screen.refreshAvailability();
    }
  }

  function mutate(control, target) {
    if (lockBusy || refresh.disabled) return;
    apply(control,null,async()=>{
      lockBusy=true;
      screen.refreshAvailability();
      let writing=false;
      try {
        // The displayed cell is enough to ask for confirmation. Read live
        // modem state and prepare the operation only after the user agrees.
        const displayedCell=target && findLockCell(current.radio,target.key,target.serving);
        if (target && !displayedCell) throw new Error('该小区已不在当前读数中，请刷新后再试。');
        const identity=displayedCell ? [
          cellBandLabel(displayedCell), 'PCI '+displayedCell.pci,
          (displayedCell.rat==='LTE'?'EARFCN ':'NR-ARFCN ')+channel(displayedCell)
        ].filter(Boolean).join(' · ')+'。' : '';
        const cachedRetention=lockState ?? (integratedProfile()?{keepAfterReboot:false}:null);
        const choice=displayedCell ? retention.choice(cachedRetention) : null;
        if (!await confirm(displayedCell?'确定要锁定该小区吗？':'确定要解除小区锁定吗？',
          identity+'锁小区和解除锁小区可能都会导致网络暂时中断。',
          displayedCell?'确认锁定':'确认解锁',false,screen,{option:choice?.label})) return;

        ++lockReads;
        notice.show('pending','正在核对锁定状态…');
        lockState=await readLockState(modem,true);
        const before=lockState;
        const cell=target && findLockCell(current.radio,target.key,target.serving);
        if (target && !cell) throw new Error('该小区已不在当前读数中，请刷新后再试。');
        const operations=cell?[observedCellLock(cell,before,current.radio)]:unlockOperations(before,lockCapabilities);
        if (!operations.length) {
          notice.clear();
          return;
        }
        for (const operation of operations) {
          if (!cell && !unlockOperations(lockState,lockCapabilities,before).some(item=>item.rat===operation.rat)) continue;
          const args={modem,operation};
          const prepared=await runPanel('lock_prepare',args);
          if (choice && typeof before.keepAfterReboot==='boolean') args.keepAfterReboot=choice.box.checked;
          writing=true;
          notice.pending();
          const receipt=await runPanel('lock_execute',{...args,revision:prepared.revision,confirmation:prepared.confirmation});
          if (receipt?.savedVerified!==true) throw new Error('模组未确认设置结果。请刷新读数。');
          lockState=await readLockState(modem,true);
          retention.update(lockState);
          const readback=lockState.groups?.[operation.rat];
          const expected=operation.entries[0];
          if (lockState.errors?.length || (cell?readback?.mode!==2 || !readback.entries?.some(entry=>
            entry.pci===expected.pci && entry.arfcn===expected.arfcn &&
            (expected.band==null || entry.band===expected.band)):readback?.mode!==0)) {
            throw new Error('回读状态与预期不符。请刷新读数。');
          }
        }
        notice.success();
        void call('cellular',{modem}).then(fresh=>{
          if (screen.isConnected && fresh.modem===modem) paint(fresh);
        }).catch(()=>{});
      } catch (error) {
        notice.clear();
        if (writing) lockState=null;
        throw error;
      } finally {
        lockBusy=false;
      }
    });
  }

  screen.addEventListener('click',event=>{
    const action=event.target.closest('button[data-cell-lock]');
    if (action) mutate(action,{key:action.dataset.cellLock,serving:action.dataset.cellSource==='serving'});
  });
  screen.mount=()=>{if (!lockBusy && !refresh.disabled) void refreshLock();};

  function paint(fresh,updateSubscription=true){
    if(fresh.modem!==modem)throw new Error('当前模组已变化，请重新打开蜂窝网络。');
    current=fresh;
    const data=fresh.radio,radio=servingRadio(data);
    const entries=data?.stale || !Array.isArray(data?.serving)?[]:uniqueCells(data.serving.filter(cell=>cell?.role!=='neighbor'));
    const cell=entries.find(entry=>cellKey(entry)===selected) || entries.find(entry=>entry===radio.cell) || entries[0];
    if(cell)selected=cellKey(cell);
    if(updateSubscription)patchReadings(subscription,subscriptionPanel(data,!!subscription.querySelector('details[open]')));
    const state=cell?'fresh':data?.stale?(data.pending && !data?.serving?.length?'reading':'stale'):data?.pending?'reading':'empty';
    const generation=networkLabel(data,radio);
    const stateText=generation || {fresh:'已读到服务小区',reading:'正在采集信号',stale:'信号数据已过期',empty:'暂无信号读数'}[state];
    const time=sampleAt(cell);
    patchReadings(identity,el('div',{class:'signal-identity'},
      el('div',{class:'signal-identity-line'},el('h2',{},radio.operator||'蜂窝网络'),
        el('span',{class:'signal-state','data-state':generation?'fresh':state},stateText))));
    patchReadings(provenance,el('div',{class:'signal-provenance'},
      el('p',{},time!=null?['采样 ',el('time',{datetime:new Date(time).toISOString()},timeOfDay.format(time))]
        :null)));
    const focusedChoice=options.contains(document.activeElement)?document.activeElement:null;
    patchReadings(options,scopeContent(entries,selected,radio.tech));
    if(focusedChoice && (options.hidden || !focusedChoice.isConnected || document.activeElement!==focusedChoice)){
      const target=options.hidden?servingHeading:[...options.children].find(choice=>choice.dataset.readingKey===focusedChoice.dataset.readingKey)||options.querySelector('[aria-pressed="true"]');
      target?.focus({preventScroll:true});
    }
    patchReadings(metricsView,metrics(cell));
    const focusedAction=servingActions.contains(document.activeElement)?document.activeElement:null;
    patchReadings(servingIdentity,cellIdentity(cell,radio.tech));
    patchReadings(servingActions,cellActions(cell,fresh.capabilities,lockBusy));
    if(focusedAction&&!focusedAction.isConnected)servingHeading.focus({preventScroll:true});
    servingRole.hidden=!cell;
    servingRole.textContent=cell?.rat==='LTE'&&radio.tech==='5G NSA'?'LTE 锚点':cell?.role==='pcc'&&cell.roleKnown!==false?'主小区':'服务小区';
    patchReadings(factsView,facts(cell));
    patchReadings(receiveView,receiveRssi(cell));
    const ca=carrierAggregation(data,radio.tech),counts=ca.groups.map(carrierGroupLabel).filter(Boolean);
    patchReadings(parametersView,parameters(cell,ca.groups));
    carrierSummary.textContent=[...(counts.length?counts:ca.state==='reported'?['未报告聚合']:[]),...(ca.dual?['LTE + NR 双连接']:[])].join(' · ');
    carrierSummary.hidden=!carrierSummary.textContent;
    patchReadings(inventory,carrierList(ca,generation));
    const focusedNeighbor=nearby.contains(document.activeElement)?document.activeElement:null;
    const view=neighborList(data,fresh.capabilities,lockBusy);
    neighborCount.textContent=`${view.count} 个小区`;
    neighborCount.hidden=!view.count;
    neighborCount.setAttribute('aria-label',`${view.count} 个小区`);
    patchReadings(nearby,view.node);
    if(focusedNeighbor && document.activeElement!==focusedNeighbor){
      (focusedNeighbor.isConnected?focusedNeighbor:neighborHeading).focus({preventScroll:true});
    }
  }
  options.addEventListener('click',event=>{
    const button=event.target.closest('button[data-reading-key]');
    if(!button || button.dataset.readingKey===selected)return;
    selected=button.dataset.readingKey;paint(current,false);
  });
  screen.updateCellular=fresh=>{if(!refresh.disabled && !lockBusy)paint(fresh);};
  paint(initial);
  return screen;
}

export function lockRetention() {
  const node=el('div',{class:'lock-retention hint',hidden:true});
  function update(state){
    node.hidden=typeof state?.keepAfterReboot!=='boolean';
    const target=state?.restoreTarget;
    node.textContent=(target==='cell'?'重启后自动锁小区':target==='band'?'重启后自动锁频':'重启后自动选网，不保持锁定')+
      (state?.restoreFailed?' · 上次启动未能确认锁定':'');
  }
  function choice(state){
    if(typeof state?.keepAfterReboot!=='boolean')return null;
    const box=el('input',{type:'checkbox',name:'keepAfterReboot',autocomplete:'off'});
    box.checked=state.keepAfterReboot;
    return {box,label:el('label',{class:'check-label lock-choice'},box,el('span',{},'重启后保持锁定'))};
  }
  return {node,update,choice};
}
