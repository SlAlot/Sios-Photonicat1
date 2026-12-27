import { call, RpcError } from './api.js';

export function panelRead(method, args = {}) {
  return call('panel_read', {method,...args});
}

export function panelControl(method, args = {}) {
  return call('panel_control', {method,payload:JSON.stringify(args)});
}

export async function panelJob(receipt, timeoutMs = 60000) {
  if (!receipt?.job) throw new RpcError('panel', '网络面板未返回操作回执。');
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 450));
    const job = await panelRead('control_result', {job:receipt.job});
    if (job.state === 'done') return job.result;
    if (job.state === 'error') throw new RpcError(job.error?.code, job.error?.message || '操作结果未确认。');
  }
  throw new RpcError('panel_timeout', '等待结果超时，请先刷新状态。');
}

export function subscriptionInfo(radio) {
  const contract = !radio?.stale && radio?.subscription?.stale !== true ? radio?.subscription : null;
  const qos = !radio?.stale && radio?.sessionQos?.stale !== true ? radio?.sessionQos : null;
  // MIPC exposes no scale flag. Only use the legacy scale when both
  // directions form whole 1024-based tiers. Never rewrite the raw RPC data.
  const rates = [contract?.dlKbps, contract?.ulKbps];
  const binary = contract?.source === 'mipc_session_qos' &&
    rates.every(n => Number.isSafeInteger(n) && n > 0 && n % 1024 === 0);
  const step = binary ? 1024 : 1000;
  return {
    down:ambr(contract?.dlKbps,step), up:ambr(contract?.ulKbps,step), apn:qos?.apn || contract?.apn || '—',
    priority:Number.isInteger(qos?.priorityLevel) ? String(qos.priorityLevel) : '未报告',
    qci:Number.isInteger(qos?.qci) ? String(qos.qci) : '未报告',
    fiveQi:Number.isInteger(qos?.fiveQi) ? String(qos.fiveQi) : '未报告'
  };
}

function ambr(kbps, step) {
  if (!Number.isFinite(kbps) || kbps <= 0) return '未报告';
  return kbps >= step ? `${Math.round(kbps / step)}Mbps` : `${Math.round(kbps)}Kbps`;
}

export function bandLockOperation(rat, bands, separate) {
  const entries = [...new Set(bands)].sort((a,b) => a-b).map(band => ({band}));
  return {rat,mode:entries.length ? 'band' : 'auto',entries,...(separate ? {target:'band'} : {})};
}

export function unlockOperations(state, capabilities, baseline = state) {
  const unavailable=()=>new Error('锁定状态读取不完整，无法确认全部解锁。请刷新锁定配置。');
  if (state?.errors?.length) throw unavailable();
  const actions=[];
  // Some modems share the cell and band configuration; clear cells first.
  for (const [type,supported,rats,lockedModes] of [
    ['cell',capabilities.lockCell,['LTE','NR'],[1,2]],
    ['band',capabilities.lockBand,['LTE','NR','NR_NSA'],[3]],
  ]) {
    if (!supported) continue;
    const separate=type==='band' && !!state.bandGroups;
    const rows=separate?state.bandGroups:state.groups;
    const previous=type==='band'?(baseline.bandGroups || baseline.groups):baseline.groups;
    if (!rows || !rats.some(rat=>rows[rat]) || rats.some(rat=>previous?.[rat]&&!rows[rat])) throw unavailable();
    for (const rat of rats) {
      if (!rows[rat]) continue;
      const {mode}=rows[rat];
      const shared=type==='cell'?(!state.bandGroups||state.bandCellExclusive):(!separate||state.bandCellExclusive);
      if (mode!==0 && !lockedModes.includes(mode) && !(shared && [1,2,3].includes(mode))) throw unavailable();
      if (lockedModes.includes(mode)) actions.push(type==='band'?bandLockOperation(rat,[],separate):{rat,mode:'auto',entries:[]});
    }
  }
  return actions;
}

export function cellLockTarget({pci, arfcn, band, scsType}, fields) {
  const target = {pci:integer(pci),arfcn:integer(arfcn)};
  if (fields.bandRequired) target.band = integer(band);
  if (fields.scsRequired) target.scsType = integer(scsType);
  return Object.values(target).every(Number.isSafeInteger) ? target : null;
}

export function cellLockFields(rat, state) {
  const requireScs=rat==='NR' && state.scsRequired===true;
  return state.cellFields?.[rat] || state.presets?.cellFields?.[rat] || {
    bandRequired:requireScs,scsRequired:requireScs,
  };
}

export function cellLockBands(rat, channel, state) {
  const ranges=state.presets?.cellRanges?.[rat] || [];
  return [...new Set(ranges.filter(row=>Number.isInteger(channel) && channel>=row.first && channel<=row.last && (channel-row.first)%(row.step || 1)===0).map(row=>row.band))];
}

export const numericCellBand = value => /^(?:n|b)?(\d+)$/i.exec(String(value ?? '').trim())?.[1];

export function cellLockOperation(rat, input, state, radio) {
  const fields=cellLockFields(rat,state);
  const row=cellLockTarget(input,{bandRequired:fields.bandRequired || fields.scsRequired});
  if (!row) return null;
  const bands=cellLockBands(rat,row.arfcn,state);
  if (String(input.band ?? '') && bands.length && !bands.includes(Number(input.band)))
    throw new Error('频段与所填信道不匹配。');
  if (fields.scsRequired) {
    const current=state.groups?.[rat];
    const spacings=state.presets?.scsKHz?.length ? state.presets.scsKHz : [15,30,60,120,240];
    const scsType=automaticCellSpacing(radio,row,current?.mode===2?current.entries:[],spacings);
    if(scsType==null) throw new Error('暂无法确认该小区的子载波间隔，请刷新读数后再试。');
    row.scsType=scsType;
  }
  if (!fields.bandRequired) delete row.band;
  return {rat,mode:'cell',entries:[row]};
}

export function observedCellLock(cell, state, radio) {
  const rat=cell.rat==='NR_NSA'?'NR':cell.rat;
  if (state.errors?.length || !state.groups?.[rat]) throw new Error('锁定状态读取不完整，请刷新读数后重试。');
  const arfcn=cell.channel ?? cell.arfcn;
  const presets=cellLockBands(rat,arfcn,state);
  const observed=[...new Set((cell.bandCandidates || []).map(numericCellBand).filter(Boolean))]
    .filter(value=>!presets.length || presets.includes(Number(value)));
  const candidates=observed.length?observed:presets;
  const band=numericCellBand(cell.band) ?? (candidates.length===1?candidates[0]:'');
  const operation=cellLockOperation(rat,{pci:cell.pci,arfcn,band},state,radio);
  if (!operation) throw new Error('无法唯一确认该小区的参数，请刷新读数或使用手动输入。');
  return operation;
}

export function automaticCellSpacing(radio, target, current, spacings) {
  const valid = index=>Number.isInteger(index) && index>=0 && index<spacings.length;
  const live = radio?.stale ? [] : [...(radio?.serving || []),
    ...(radio?.neighborState?.stale || radio?.neighborState?.status==='stale' ? [] : radio?.neighbors || [])];
  const matching = live.filter(row=>row && !row.stale && ['NR','NR_NSA'].includes(row.rat) &&
    Number(row.pci)===target.pci && Number(row.channel ?? row.arfcn)===target.arfcn &&
    (row.band ? String(row.band).toLowerCase()==='n'+target.band : (row.bandCandidates || []).includes('n'+target.band)));
  const observed = new Set(matching.map(row=>valid(row.scsType)?row.scsType:spacings.indexOf(Number(row.scsKHz))).filter(valid));
  if (observed.size) return observed.size===1?[...observed][0]:null;
  const saved = (current || []).find(row=>row.pci===target.pci && row.arfcn===target.arfcn && row.band===target.band && valid(row.scsType));
  if (saved) return saved.scsType;
  // TS 38.104 §5.4.3.3: these FR1 bands have only one SSB SCS.
  const uniqueSsb = {77:30,78:30,79:30};
  const fallback = spacings.indexOf(uniqueSsb[target.band]);
  return valid(fallback)?fallback:null;
}

function integer(value) {
  return /^\d+$/.test(String(value ?? '')) ? Number(value) : NaN;
}
