import {el, icon} from './ui.js';

export function freshNeighbors(radio) {
  const state = radio?.neighborState;
  if (radio?.stale || radio?.neighborsSupported === false || state?.stale ||
      (state?.status && state.status !== 'reported') || !Array.isArray(radio?.neighbors)) return [];
  return radio.neighbors.filter(cell => cell && !cell.stale);
}

export function neighborKey(cell) {
  const channel = cell.channel ?? cell.arfcn;
  const maxPci = {LTE:503, NR:1007, NR_NSA:1007}[cell.rat];
  if (!maxPci || !Number.isInteger(cell.pci) || cell.pci < 0 || cell.pci > maxPci ||
      !Number.isInteger(channel) || channel < 0 || channel > (cell.rat === 'LTE' ? 262143 : 3279165)) return null;
  return `${cell.rat}.${cell.pci}.${channel}`;
}

// Display hint only. Never change the modem reading or the lock options.
export function cellBandLabel(cell,radio) {
  if (cell?.band) return cell.band;
  const bands = Array.isArray(cell?.bandCandidates) ? cell.bandCandidates : [];
  const channel = cell?.channel ?? cell?.arfcn;
  if (bands.length > 1 && Number.isInteger(channel) && !radio?.stale && Array.isArray(radio?.carriers)) {
    const matches = new Set(radio.carriers.filter(c => c && !c.stale && c.rat === cell.rat &&
      (c.channel ?? c.arfcn) === channel && bands.includes(c.band)).map(c => c.band));
    if (matches.size === 1) return [...matches][0];
  }
  return bands.join(' / ') || '频段未报告';
}

export function findNeighbor(radio, key) {
  return freshNeighbors(radio).find(cell => neighborKey(cell) === key);
}

// Touch and trackpad scrolling stay native. Mouse capture starts only after an intentional drag.
function enableMouseDrag(strip) {
  let start = null;
  let dragged = false;
  strip.addEventListener('pointerdown', event => {
    if (event.pointerType !== 'mouse' || event.button !== 0) return;
    dragged = false;
    start = {x:event.clientX, left:strip.scrollLeft, id:event.pointerId};
  });
  strip.addEventListener('pointermove', event => {
    if (!start || event.pointerId !== start.id) return;
    if (!(event.buttons & 1)) { start = null; return; }
    const delta = event.clientX - start.x;
    if (!dragged && Math.abs(delta) < 5) return;
    if (!dragged) strip.setPointerCapture(event.pointerId);
    dragged = true;
    strip.scrollLeft = start.left - delta;
  });
  for (const event of ['pointerup','pointercancel','lostpointercapture']) {
    strip.addEventListener(event, () => { start = null; });
  }
  strip.addEventListener('click', event => {
    if (dragged && event.detail && event.pointerType !== 'touch') {
      event.preventDefault();
      event.stopPropagation();
    }
    dragged = false;
  }, true);
  strip.addEventListener('pointerdown', event => { if (event.pointerType !== 'mouse') dragged = false; });
}

export function homeNeighbors(radio) {
  const rows = freshNeighbors(radio);
  const scrollable = rows.length > 3;
  const meta = rows.length ? el('span', {class:'neighbor-meta'},
    el('span', {}, `发现 ${rows.length} 个`),
    scrollable ? el('span', {class:'neighbor-scroll-hint'}, '横向滑动', icon('chevron-right')) : null) : (!radio?.stale&&!radio?.neighborState?.stale&&({disabled:'NR 邻区测量未开启',empty:'模组未上报邻区',error:'邻区查询失败',unparsed:'邻区格式未识别'})[radio?.neighborState?.status])||'暂未读取到邻区';
  const header = el('div', {class:'neighbor-head'}, el('strong', {}, '邻区'), meta);
  const section = el('section', {class:'home-neighbors', 'aria-label':'邻区', 'data-scrollable':scrollable ? 'true' : 'false'}, header);
  if (!rows.length) return section;
  const strip = el('div', {class:'neighbor-strip', 'data-scrollable':scrollable ? 'true' : 'false'});
  for (const cell of rows) {
    const key = neighborKey(cell);
    const band = cellBandLabel(cell,radio);
    const title = `${band} · PCI ${cell.pci ?? '—'}`;
    const signal = Number.isFinite(cell.rsrp) ? `${cell.rsrp} dBm` : '—';
    const linkable = key && radio.modemId && radio.lockCell !== false;
    const params = linkable && new URLSearchParams({from:'overview', modem:radio.modemId, cell:key});
    const attrs = linkable ? {href:'#internet/cellular/locks?'+params, draggable:'false', 'aria-label':`${title}，${signal}，查看锁小区`} : {};
    strip.append(el(linkable ? 'a' : 'div', {class:'neighbor-pill', ...attrs},
      el('span', {class:'neighbor-dot','aria-hidden':'true'}),
      el('span', {}, el('strong', {}, title), el('small', {}, signal))));
  }
  enableMouseDrag(strip);
  section.append(strip);
  return section;
}
