// A numeric reading keeps the newest sample available to assistive technology
// immediately. The previous value exists only as a temporary visual overlay.
const rolls = new Map();
const reduced = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)');
const compact = globalThis.matchMedia?.('(max-width: 46rem), (pointer: coarse) and (max-device-width: 37rem)');
const leanMotion = () => !reduced?.matches && !document.hidden;
const numeric = text => Number.parseFloat(text.replaceAll(',', ''));

function stopRoll(node) {
  const active = rolls.get(node);
  if (!active) return;
  rolls.delete(node);
  active.animations.forEach(animation => animation.cancel());
  active.previous.remove();
}

if (reduced) {
  const stopAll = () => { for (const node of rolls.keys()) stopRoll(node); };
  reduced.addEventListener('change', () => { if (reduced.matches) stopAll(); });
  document.addEventListener('visibilitychange', () => { if (document.hidden) stopAll(); });
}

export function rollingReading(el, text, attrs = {}) {
  return el('span', {...attrs, 'data-rolling-reading': ''}, el('span', {class: 'reading-current'}, text));
}

export function setRollingReading(node, text) {
  const label = node.firstElementChild;
  const next = String(text);
  const old = label.textContent;
  if (next === old) return;
  stopRoll(node);
  label.textContent = next;
  const before = numeric(old), after = numeric(next);
  if (!node.isConnected || !label.animate || !leanMotion() || !Number.isFinite(before) || !Number.isFinite(after)) return;
  // A unit change still rolls the entire readout without implying interpolated samples.
  const sign = Math.sign(after - before) || 1;
  const previous = document.createElement('span');
  previous.className = 'reading-previous';
  previous.dataset.readingText = old;
  previous.setAttribute('aria-hidden', 'true');
  node.append(previous);
  const mobile = compact?.matches;
  const step = mobile ? '3px' : '55%';
  const offset = direction => `translate3d(0, ${direction < 0 ? '-' : ''}${step}, 0)`;
  const still = 'translate3d(0, 0, 0)';
  const timing = {duration: mobile ? 240 : 280, easing: 'cubic-bezier(.24,.64,.24,1)'};
  const animations = [
    label.animate([{transform: offset(sign), opacity: mobile ? 0 : .15}, {transform: still, opacity: 1}], timing),
    previous.animate([{transform: still, opacity: mobile ? 1 : .8}, {transform: offset(-sign), opacity: 0}], timing),
  ];
  const active = {animations, previous};
  rolls.set(node, active);
  animations[0].finished.then(() => { if (rolls.get(node) === active) stopRoll(node); }, () => {});
}

export function readingMeter(el, {value, min = 0, max = 100, label, className = ''}) {
  const ratio = Math.max(0, Math.min(1, (value - min) / (max - min)));
  const fill = el('span', {class: 'reading-meter-fill', 'aria-hidden': 'true'});
  fill.style.setProperty('--reading-level', String(ratio));
  return el('span', {class: 'reading-meter-track'},
    el('meter', {class: ('sr-only ' + className).trim(), min, max, value, 'aria-label': label}),
    fill);
}

// Read-only subtrees keep their links and focused nodes while telemetry changes.
// Never use this on an editable form: its draft and submission own those controls.
// Stateful islands supply keyed placeholders in `next` and own their updates.
export function patchReadings(current, next, preserved) {
  if (preserved?.has(current)) return;
  if (current.classList.contains('reading-meter-fill') && next.classList.contains('reading-meter-fill')) {
    const level = next.style.getPropertyValue('--reading-level');
    if (current.style.getPropertyValue('--reading-level') !== level) current.style.setProperty('--reading-level', level);
    return;
  }
  for (const attr of [...current.attributes]) if (!next.hasAttribute(attr.name)) current.removeAttribute(attr.name);
  for (const attr of next.attributes) if (current.getAttribute(attr.name) !== attr.value) current.setAttribute(attr.name,attr.value);
  if (current.hasAttribute('data-rolling-reading')) {
    setRollingReading(current,next.firstElementChild.textContent);
    return;
  }
  const identity = node => node.nodeType === 1
    ? node.getAttribute('id') || node.getAttribute('data-reading-key') || node.getAttribute('href') || '' : '';
  const same = (a,b) => a.nodeType === b.nodeType && a.nodeName === b.nodeName && identity(a) === identity(b);
  let cursor = current.firstChild;
  for (const incoming of [...next.childNodes]) {
    let matching = cursor;
    while (matching && !same(matching,incoming)) matching = matching.nextSibling;
    if (!matching) {
      current.insertBefore(incoming,cursor);
      continue;
    }
    if (matching !== cursor) current.insertBefore(matching,cursor);
    if (matching.nodeType === 1) patchReadings(matching,incoming,preserved);
    else if (matching.nodeValue !== incoming.nodeValue) matching.nodeValue = incoming.nodeValue;
    cursor = matching.nextSibling;
  }
  while (cursor) {
    const obsolete = cursor;
    cursor = cursor.nextSibling;
    obsolete.remove();
  }
}
