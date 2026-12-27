import {visible} from './features.js';
// Shared DOM controls. Labels, keyboard behavior and secret-field feedback are
// reused by every page; rendering never accepts HTML from device values.
export function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  if(tag==='a' && attrs.href?.startsWith('#') && !visible(attrs.href)){
    node.hidden=true;
    attrs={...attrs,hidden:true,href:null};
  }
  for (const [key,value] of Object.entries(attrs)) {
    if (key.startsWith('on')) node.addEventListener(key.slice(2),value);
    else if (key === 'value') {
      if (tag === 'progress') node.setAttribute('value',value);
      else node.value = value;
    }
    else if (value === true) node.setAttribute(key,'');
    else if (value !== false && value != null) node.setAttribute(key,value);
  }
  if (tag === 'a' && typeof attrs.href === 'string' && !attrs.href.startsWith('#')) {
    if (['http:', 'https:'].includes(node.protocol) && /^\/cgi-bin\/luci(?:\/|$)/.test(node.pathname)) {
      node.target = '_blank';
      node.rel = 'noopener';
    }
  }
  for (const child of children.flat(Infinity)) {
    if (child != null && typeof child !== 'boolean') node.append(child instanceof Node ? child : document.createTextNode(child));
  }
  return node;
}

export function icon(name) {
  return el('i', {class:'icon glyph-' + name,'aria-hidden':'true'});
}

export function brandLogo() {
  return el('span',{class:'brand-logo','aria-hidden':'true'},
    el('img',{class:'logo-light',src:'./brand/logo-light.svg?v=1.0.0-37',alt:'',width:532,height:479}),
    el('img',{class:'logo-dark',src:'./brand/logo-dark.svg?v=1.0.0-37',alt:'',width:532,height:479}));
}

export function button(label, handler, opts = {}) {
  const klass = 'btn' + (opts.primary ? ' btn-primary' : '') + (opts.danger ? ' btn-danger' : '');
  return el('button',{class:klass,type:opts.submit ? 'submit' : 'button',onclick:handler},
    opts.icon ? icon(opts.icon) : null, label);
}

export function link(label, target, glyph) {
  return el('a',{class:'btn',href:target},glyph ? icon(glyph) : null,label);
}

export function card(title, ...content) {
  return el('section',{class:'card'},
    title ? el('div',{class:'card-header'},el('h2',{},title)) : null,
    el('div',{class:'group'},content));
}

export function pageMessage(title, detail, {tone='info', action} = {}) {
  const glyph = {info:'info', empty:'monitor-smartphone', error:'circle-x'}[tone];
  return el('section',{class:'page-message','data-tone':tone},
    el('span',{class:'page-message-symbol','aria-hidden':'true'},icon(glyph)),
    el('div',{class:'page-message-copy'},el('h2',{},title),detail ? hint(detail) : null),
    action ? el('div',{class:'page-message-action'},action) : null);
}

export function iconButton(label, glyph, handler) {
  return el('button',{class:'chrome-button',type:'button',onclick:handler,'aria-label':label,title:label},icon(glyph));
}

export function statusList(pairs, paired = false) {
  return el('dl',{class:paired ? 'status-list paired-details' : 'status-list'},
    pairs.map(([name,value]) => el('div',{},el('dt',{},name),el('dd',{},value))));
}
export function badge(label,tone = '') { return el('span',{class:'tag '+tone},label); }
export function hint(value) { return el('p',{class:'hint'},value); }

// Inset grouped rows separate navigation from editing (HIG Lists and tables).
export function settingRow(title, target, glyph, value = '', detail = '') {
  return el('a',{class:'setting-row',href:target},
    glyph ? el('span',{class:'setting-symbol','data-glyph':glyph},icon(glyph)) : null,
    el('span',{class:'setting-copy'},el('span',{class:'setting-title'},title),detail ? el('small',{},detail) : null),
    value ? el('span',{class:'setting-value'},value) : null,icon('chevron-right'));
}
export function settingsPage(...content) { return el('div',{class:'stack settings-page'},content); }
export function openTool(tool) {
  // Mount the existing capability-checked controls as a dedicated screen. Keeping
  // the details node preserves its lazy read; only its redundant heading is hidden.
  tool.classList.add('tool-screen');
  tool.open = true;
  return tool;
}

export function select(name, entries, current) {
  const control = el('select',{name});
  for (const [value,label] of Object.entries(entries)) control.append(el('option',{value},label));
  control.value = current;
  return control;
}
export function field(title, control) {
  if (control.matches('input,select,textarea') && !control.hasAttribute('aria-label')) control.setAttribute('aria-label',title);
  const caption = el('span',{},title);
  if (control.matches('select')) return el('div',{class:'select-field'},caption,control);
  return el('label',{},caption,control);
}
export function formSection(title,detail,...children) {
  return el('fieldset',{class:'form-section'},el('legend',{},title),detail?hint(detail):null,...children);
}
export function actionRow(title,detail,handler,value='') {
  return el('button',{type:'button',class:'setting-row action-row',onclick:handler},
    el('span',{class:'setting-copy'},el('span',{class:'setting-title'},title),detail?el('small',{},detail):null),
    value?el('span',{class:'setting-value'},value):null,icon('chevron-right'));
}
// All secret fields share the same icon, hit area and visibility reset.
export function passwordField(control,label) {
  const glyph=icon('eye');
  const reveal=el('button',{type:'button',class:'password-toggle','aria-label':label,'aria-pressed':'false',
    title:label,onclick:()=>setVisible(control.type === 'password')},glyph);
  function setVisible(shown) {
    const selection=[control.selectionStart,control.selectionEnd];
    control.type=shown?'text':'password';
    glyph.className='icon glyph-'+(shown?'eye-off':'eye');
    reveal.setAttribute('aria-pressed',String(shown));
    if(selection[0]!=null)control.setSelectionRange(...selection);
  }
  const root=el('span',{class:'password-field'},control,reveal);
  root.hide=()=>setVisible(false);
  control.addEventListener('input',()=>{if(!control.value)root.hide();});
  return root;
}
