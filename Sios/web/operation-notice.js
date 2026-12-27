import {el,icon} from './ui.js';

export const processingSettings = '正在处理您的设置，请稍后…';

let host, session=0;
const active = new Set();

export function mountFeedbackLayer(node) {
  host ??= el('div',{class:'feedback-layer'});
  if (!host.isConnected) document.body.append(host);
  host.append(node);
}

const glyphs = {pending:'activity',success:'check',warning:'activity',error:'circle-x'};

export function operationNotice() {
  const owner=session;
  let card, timer, current;
  function clear() {
    clearTimeout(timer);
    card?.remove();
    card = current = null;
    active.delete(clear);
  }
  function show(kind, message, {detail,actions=[],key}={}) {
    if(owner!==session)return;
    const signature = JSON.stringify([kind,message,detail,actions.map(node=>node.textContent),key]);
    if (signature === current) return;
    const body = el('span',{class:'operation-notice-message',role:kind==='error'?'alert':'status'},
      el('strong',{},message),detail?el('small',{},detail):null);
    const content = [icon(glyphs[kind]),body];
    if (actions.length) content.push(el('div',{class:'operation-notice-actions'},actions));
    clearTimeout(timer);
    if (!card) {
      card = el('section',{class:'operation-notice'});
      mountFeedbackLayer(card);
      active.add(clear);
    }
    current = signature;
    card.dataset.kind = kind;
    card.toggleAttribute('data-actions',actions.length>0);
    card.replaceChildren(...content);
    if (kind!=='pending' && !actions.length) timer = setTimeout(clear,kind==='success'?3600:7500);
  }
  return {show,clear,
    pending:()=>show('pending',processingSettings),
    success:()=>show('success','设置成功'),
  };
}

export function clearOperationNotices() {
  ++session;
  for (const clear of active) clear();
}
