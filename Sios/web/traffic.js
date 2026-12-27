import {rollingReading, setRollingReading} from './readings.js';

// Device accounting is read from wlmb-server. The browser only renders live activity.
export function usageTotals(usage) {
  if (usage?.stale === true) return {today: null, month: null};
  const total = value => Number.isFinite(value) && value >= 0 ? value : null;
  return {today: total(usage?.todayBytes), month: total(usage?.monthBytes)};
}

const bitUnits = ['bps', 'Kbps', 'Mbps', 'Gbps', 'Tbps'];
function bitExponent(value) {
  return Math.min(4, Math.max(0, Math.floor(Math.log10(Math.max(1, value)) / 3)));
}

export function bitRate(bytesPerSecond) {
  if (!Number.isFinite(bytesPerSecond) || bytesPerSecond < 0) return '—';
  const bits = bytesPerSecond * 8;
  const exponent = bitExponent(bits);
  return (bits / 1000 ** exponent).toLocaleString('zh-CN', {
    maximumFractionDigits: exponent ? 2 : 0,
  }) + ' ' + bitUnits[exponent];
}

function finiteRate(value) {
  return Number.isFinite(value) && value >= 0 ? value : null;
}

function rateText(value, bytes, bits) {
  const rate = finiteRate(value);
  if (rate === null) return '—';
  return bits ? bitRate(rate) : bytes(rate) + '/s';
}

function activityX(index, length) {
  return length === 1 ? 599 : 1 + 598 * index / (length - 1);
}

function activityY(rate, max) {
  return 147 - Math.min(1, rate / max) * 140;
}

export function activityPaths(points, key, max) {
  let line = '', area = '', start = null, end;
  function closeArea() {
    if (start !== null) area += ` L${end} 160 L${start} 160 Z`;
    start = null;
  }
  points.forEach((point, index) => {
    if (!Number.isFinite(point[key])) { closeArea(); return; }
    const x = points.length === 1 ? '599' : activityX(index, points.length).toFixed(2);
    const y = activityY(point[key], max).toFixed(2);
    const command = `${start === null ? 'M' : ' L'}${x} ${y}`;
    line += command;
    area += command;
    start ??= x;
    end = x;
  });
  closeArea();
  return { line, area };
}

function liveChart({ el, svg, bytes, bits, chartPathMotion }) {
  const graph = svg('svg', {
    class: 'traffic-live-svg',
    viewBox: '0 0 600 160',
    preserveAspectRatio: 'none',
    'aria-hidden': 'true',
  });
  const grid = [28, 74, 120].map(y => svg('line', {
    class: 'traffic-live-grid', x1: '0', x2: '600', y1: String(y), y2: String(y),
  }));
  const receiveArea = svg('path', { class: 'traffic-live-area receive', d: '' });
  const sendArea = svg('path', { class: 'traffic-live-area send', d: '' });
  const receiveLine = svg('path', { class: 'traffic-live-line receive', d: '' });
  const sendLine = svg('path', { class: 'traffic-live-line send', d: '' });
  graph.append(...grid, receiveArea, sendArea, receiveLine, sendLine);
  const empty = el('p', { class: 'traffic-live-empty' }, '等待实时流量读数');
  const marker = el('div', { class: 'traffic-live-marker', 'aria-hidden': 'true' });
  const dots = ['receive', 'send'].map(direction => el('span', {
    class: `traffic-live-dot ${direction}`, 'aria-hidden': 'true',
  }));
  const time = el('time');
  const down = el('strong');
  const up = el('strong');
  const readout = el('div', { class: 'traffic-live-readout', 'aria-hidden': 'true' }, time,
    el('div', {}, el('span', {}, '下行'), down),
    el('div', {}, el('span', {}, '上行'), up));
  const root = el('div', { class: 'traffic-live-chart', role: 'slider',
    'aria-label': '实时流量采样', 'aria-valuemin': '0' }, graph, empty, marker, ...dots, readout);
  const timeFormat = new Intl.DateTimeFormat('zh-CN', {
    hour: '2-digit', minute: '2-digit', second: '2-digit', hourCycle: 'h23',
  });
  let points = [], selected = null, input = null, touch = null, max = 1;

  let shapes = [];
  function renderSelection() {
    const index = selected ? points.indexOf(selected) : -1;
    if (index < 0) selected = input = null;
    marker.hidden = readout.hidden = !selected;
    for (const dot of dots) dot.hidden = true;
    const activeIndex = index < 0 ? Math.max(0, points.length - 1) : index;
    const point = points[activeIndex];
    root.setAttribute('aria-valuenow', String(activeIndex));
    if (!point || empty.hidden === false) {
      root.setAttribute('aria-valuetext', '等待读数');
      return;
    }
    const label = timeFormat.format(point.observed);
    const download = rateText(point.rx, bytes, bits);
    const upload = rateText(point.tx, bytes, bits);
    root.setAttribute('aria-valuetext', `${label}，下行 ${download}，上行 ${upload}`);
    if (!selected) return;
    const x = activityX(index, points.length) / 6;
    root.style.setProperty('--traffic-marker-x', `${x}%`);
    for (const [i, rate] of [point.rx, point.tx].entries()) {
      if (rate === null) continue;
      dots[i].style.top = `${activityY(rate, max) / 1.6}%`;
      dots[i].hidden = false;
    }
    readout.classList.toggle('on-left', x > 50);
    time.textContent = label;
    down.textContent = download;
    up.textContent = upload;
  }

  function select(index, source) {
    const point = points[Math.max(0, Math.min(points.length - 1, index))];
    if (point === selected && input === source) return;
    if (point && !selected) {
      for (const [path, d] of shapes) chartPathMotion(path, d, true);
    }
    selected = point;
    input = source;
    renderSelection();
  }

  function clear() {
    if (!selected) return;
    selected = null;
    renderSelection();
  }

  function inspect(event, source) {
    if (!empty.hidden) return;
    const box = root.getBoundingClientRect();
    if (!box.width) return;
    const x = (event.clientX - box.left) * 600 / box.width;
    select(Math.round((x - 1) * (points.length - 1) / 598), source);
  }
  root.addEventListener('pointerenter', event => {
    if (event.pointerType === 'mouse' || event.pointerType === 'pen') inspect(event, 'hover');
  });
  root.addEventListener('pointerleave', () => { if (input === 'hover') clear(); });
  root.addEventListener('pointerdown', event => {
    if (event.pointerType !== 'touch' || !empty.hidden) return;
    if (!event.isPrimary) {
      touch = null;
      clear();
      return;
    }
    touch = {id: event.pointerId, x: event.clientX, y: event.clientY, dragging: false};
  });
  root.addEventListener('pointermove', event => {
    if (event.pointerType === 'mouse' || event.pointerType === 'pen') {
      inspect(event, 'hover');
      return;
    }
    if (touch?.id !== event.pointerId) return;
    if (!touch.dragging) {
      const dx = Math.abs(event.clientX - touch.x);
      const dy = Math.abs(event.clientY - touch.y);
      if (Math.max(dx, dy) < 8) return;
      if (dx <= dy * 1.15) {
        touch = null;
        clear();
        return;
      }
      touch.dragging = true;
    }
    inspect(event, 'touch');
  });
  root.addEventListener('pointerup', event => {
    if (touch?.id !== event.pointerId) return;
    const isTap = Math.max(Math.abs(event.clientX - touch.x), Math.abs(event.clientY - touch.y)) < 8;
    const shouldInspect = touch.dragging || isTap;
    touch = null;
    if (!shouldInspect) return;
    root.focus({preventScroll: true});
    inspect(event, 'touch');
  });
  function cancelTouch(event) {
    if (touch?.id !== event.pointerId) return;
    touch = null;
    clear();
  }
  root.addEventListener('pointercancel', cancelTouch);
  root.addEventListener('lostpointercapture', cancelTouch);
  root.addEventListener('blur', () => {
    if (input !== 'hover') clear();
  });
  root.addEventListener('keydown', event => {
    if (!empty.hidden) return;
    if (event.key === 'Escape' && selected) { clear(); event.stopPropagation(); return; }
    const index = selected ? points.indexOf(selected) : points.length - 1;
    const target = {Home: 0, End: points.length - 1,
      ArrowLeft: index - 1, ArrowRight: index + 1, ArrowDown: index - 1, ArrowUp: index + 1}[event.key];
    if (target === undefined) return;
    event.preventDefault();
    select(target, 'keyboard');
  });

  root.draw = samples => {
    points = samples;
    const values = points.flatMap(point => [point.rx, point.tx]).filter(Number.isFinite);
    max = Math.max(1, ...values);
    const receive = activityPaths(points, 'rx', max);
    const send = activityPaths(points, 'tx', max);
    shapes = [[receiveLine, receive.line], [sendLine, send.line], [receiveArea, receive.area], [sendArea, send.area]];
    for (const [path, d] of shapes) chartPathMotion(path, d, !!selected);
    empty.hidden = values.length > 0;
    if (!empty.hidden) selected = null;
    root.tabIndex = empty.hidden ? 0 : -1;
    root.setAttribute('aria-disabled', String(!empty.hidden));
    root.setAttribute('aria-valuemax', String(Math.max(0, points.length - 1)));
    renderSelection();
  };
  return root;
}

export const TRAFFIC_SAMPLE_MS = 3_000;

export function trafficComponents({ el, svg, bytes, chartPathMotion = (path, value) => path.setAttribute('d', value) }) {
  let bits = false;
  try {
    bits = localStorage.getItem('sios-rate-unit') === 'bits';
  } catch {}
  const maxPoints = 30;
  const historyMs = maxPoints * TRAFFIC_SAMPLE_MS;

  function realtime(system) {
    let lastObserved = null;
    const points = [];
    const values = ['下行', '上行'].map(label => ({
      label,
      number: rollingReading(el, '—', {class:'rate-reading'}),
    }));
    const metrics = el('div', { class: 'live-rates', role: 'group', 'aria-label': '当前传输速率' },
      ...values.map(({ label, number }) => el('div', { class: 'live-rate' },
        el('span', { class: 'rate-key' }, el('span', { class: 'rate-dot' }), label), number,
      )),
    );
    const chart = liveChart({ el, svg, bytes, bits, chartPathMotion });
    const root = el('div', { class: 'realtime-traffic', 'data-reading-key': 'traffic-plot' },
      el('div', { class: 'traffic-workspace' }, metrics, chart),
    );

    root.update = system => {
      const timestamp = system?.observedAtMs;
      const observed = Number.isFinite(timestamp) && Math.abs(timestamp) <= 8.64e15 ? timestamp : Date.now();
      const rates = system?.stale ? null : system?.rates;
      const rx = finiteRate(rates?.downloadBytesPerSecond);
      const tx = finiteRate(rates?.uploadBytesPerSecond);
      if (observed === lastObserved && points.at(-1)?.rx === rx && points.at(-1)?.tx === tx) return;
      lastObserved = observed;
      const arrival = performance.now();
      points.push({observed, arrival, rx, tx});
      while (points.length > maxPoints || arrival - points[0].arrival > historyMs) points.shift();
      [rx, tx].forEach((value, index) => {
        setRollingReading(values[index].number, rateText(value, bytes, bits));
      });
      chart.draw(points);
    };
    root.update(system);
    return root;
  }

  return { realtime };
}
