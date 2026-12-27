const band = row => String(row?.band ?? '').trim().toLowerCase();
const isNr = row => /^n\d+$/.test(band(row));
const enabled = value => ![false,0,'0','false','off','disabled'].includes(typeof value==='string'?value.toLowerCase():value);

// Same display policy as the Network Panel mini-program, not a modem certification.
export function networkLabel(radio, serving) {
  if (!radio || radio.stale) return '';
  const cells = (radio.serving || []).filter(row=>row && !row.stale && row.role!=='neighbor');
  const reported = String(radio.networkGeneration || radio.networkType || serving?.tech || radio.rat || radio.network || '').toUpperCase();
  const carriers = new Map();
  for (const row of radio.carriers || []) {
    if (!isNr(row) || row.stale || row.role==='neighbor' || !enabled(row.enabled)) continue;
    // A configured secondary still belongs to the CA group while it is in standby.
    const configuredSecondary = row.role === 'scc' && row.configured === true;
    if (!enabled(row.active) && !configuredSecondary) continue;
    const channel = row.channel ?? row.arfcn;
    const key=`${band(row)}|${channel}|${row.pci ?? ''}`;
    if (Number.isInteger(channel) && !carriers.has(key)) carriers.set(key,row.dlBandwidthMHz);
  }
  const count = carriers.size, widths = [...carriers.values()];
  const width = widths.every(value=>Number.isFinite(value) && value>0)?widths.reduce((sum,value)=>sum+value,0):0;
  const operator = String(radio.operator || radio.operatorName || radio.plmn || [serving?.cell?.mcc,serving?.cell?.mnc].join('')).replace(/[\s_-]/g,'').toLowerCase();
  const three = /移动|广电|chinamobile|cmcc|broadnet|cbn|^460(?:00|02|04|07|08|15)$/.test(operator);
  const wide = /联通|电信|unicom|telecom|cucc|ctcc|^460(?:01|06|09|03|05|11)$/.test(operator);
  const advanced = [radio.is5GAdvanced,radio.is5GA].some(value=>value===true || value===1 || String(value).toLowerCase()==='true') ||
    /5G[\s-]?A|NR[\s-]?ADVANCED/.test(reported);
  if (enabled(radio.caEnabled) && (three?count>=3:wide?count>=2&&width>=200:count>=2&&advanced)) return '5GA';
  if (count || cells.some(row=>isNr(row) || ['NR','NR_NSA'].includes(row.rat)) || /\b(?:NR|NSA|SA)\b|5G|EN-DC/.test(reported)) return '5G';
  if (/LTE|4G/.test(reported) || cells.some(row=>row.rat==='LTE')) return '4G';
  if (/3G|UMTS|WCDMA|HSPA|HSDPA|HSUPA|TD[- ]?SCDMA|EVDO/.test(reported)) return '3G';
  if (/2G|GSM|GPRS|EDGE|GERAN/.test(reported)) return '2G';
  return '';
}
