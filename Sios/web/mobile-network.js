import {feature,supports} from './features.js';
import {operationNotice} from './operation-notice.js';
import {settingRow,el, card, button, field, hint, select, settingsPage, statusList} from './ui.js';

export function mobileNetworkPage({call, confirm}) {
  const settingsNotice = operationNotice();
  const profile = el('div', {class:'settings-form'});
  const radio = el('div', {class:'settings-form'});
  const page = settingsPage(card('蜂窝网络', radio), card('APN 与拨号协议', profile));
  let pending = false;

  function controls(disabled) {
    for (const control of page.querySelectorAll('button, input, select')) {
      if (control.matches('[role="switch"]')) control.setAttribute('aria-busy',String(disabled && !control.hasAttribute('data-unavailable')));
      control.disabled = disabled || control.hasAttribute('data-unavailable');
    }
  }

  async function save(args, title, description) {
    if (pending || !await confirm(title, description, '确认', false, page) || pending || !page.isConnected) return;
    pending = true;
    controls(true);
    settingsNotice.pending();
    try {
      const result = await call('mobile_network_save', args);
      if (result.reconnecting) settingsNotice.show('success','设置已保存，正在重新拨号');
      else settingsNotice.success();
      if (page.isConnected)await refresh();
    } catch (error) {
      settingsNotice.show('error','设置失败',{detail:error.message});
    } finally {
      pending = false;
      controls(false);
    }
  }

  function draw(data) {
    const flightKnown = typeof data.flight === 'boolean';
    const ratOptions = Object.fromEntries(data.options ?? []);
    const knownRat = typeof data.rat === 'string' && Object.hasOwn(ratOptions, data.rat);
    // Build in vendor order. Numeric keys of a JavaScript object sort by value.
    const rat = el('select', {name:'rat'},
      knownRat ? null : el('option', {value:'', disabled:true}, data.rat ? `当前模式 ${data.rat}` : '暂未读取'),
      (data.options ?? []).map(([id, label]) => el('option', {value:id}, label)));
    rat.value = knownRat ? data.rat : '';
    const ratSave = button('应用驻网策略', () => save({action:'rat',rat:rat.value}, '修改驻网策略', '蜂窝连接可能短暂中断，应用后会自动重新拨号。'), {primary:true});
    if (!flightKnown || data.flight || !data.rat) {
      for (const control of [rat, ratSave]) { control.setAttribute('data-unavailable',''); control.disabled = true; }
    }
    const flightToggle = el('button', {type:'button',class:'ios-switch',role:'switch',
      'aria-checked':String(data.flight === true),'aria-label':'飞行模式',
      onclick:() => {
        const enabled = !data.flight;
        void save({action:'flight',flight:enabled}, enabled ? '开启飞行模式' : '关闭飞行模式',
          enabled ? '蜂窝连接会断开。' : '射频将开启，并恢复开启飞行模式前的拨号状态。');
      }}, el('span', {class:'switch-track','aria-hidden':'true'}, el('span')));
    if (!flightKnown || !supports("mobile_network_save")) { flightToggle.setAttribute('data-unavailable',''); flightToggle.disabled = true; }
    const flightRow = el('label', {class:'switch-row mobile-network-flight'},
      el('span', {class:'switch-copy'}, el('strong', {}, '飞行模式')), flightToggle);
    if(feature('swrt')){
      radio.replaceChildren(flightRow,button('重新读取',refresh,{icon:'refresh-cw'}));
      profile.replaceChildren(supports('modem_action')?settingRow('拨号与驻网策略','#internet/cellular/dial','cellular','','设置 APN、IP 协议与网络模式'):hint('当前账号无拨号管理权限。'));
      return;
    }
    radio.replaceChildren(flightRow,
      ...(flightKnown ? [] : [hint('暂时无法读取射频状态，可重新读取。')]),
      field('驻网策略', rat),
      el('div', {class:'actions'}, ratSave, button('重新读取', refresh, {icon:'refresh-cw'})));

    const apnMode = select('apnMode', {auto:'自动获取',manual:'自定义 APN'}, data.automatic ? 'auto' : 'manual');
    const apn = el('input', {type:'text',name:'apn',maxlength:100,spellcheck:'false',value:data.apn || ''});
    const apnField = el('div', {}, field('APN',apn));
    apn.oninput=()=>apn.setCustomValidity('');
    const syncApn = () => { apn.setCustomValidity('');apn.disabled=apnMode.value==='auto'; apnField.hidden = apnMode.value === 'auto'; apn.required = !apnField.hidden; };
    apnMode.addEventListener('change', syncApn);
    syncApn();
    const iptype = select('iptype', {'1':'仅 IPv4','2':'仅 IPv6','3':'IPv4 / IPv6 双栈'}, data.iptype);
    const form = el('form', {class:'settings-form', onsubmit:event => {
      event.preventDefault();
      const automatic=apnMode.value==='auto';
      const value=automatic?'':apn.value.trim();
      if(!automatic && !value.split('.').every(part=>/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(part))) {
        apn.setCustomValidity('每段限 1 至 63 个英文字母、数字或连字符，首尾不能为连字符。');
        apn.reportValidity();return;
      }
      void save({action:'profile',automatic,apn:value,iptype:iptype.value},
        '保存 APN 与拨号协议', '设置会在下一次拨号时生效，当前蜂窝连接可能短暂中断。');
    }}, field('APN 模式',apnMode), apnField, field('拨号协议',iptype),
    el('div', {class:'actions'}, button('保存并应用', () => {}, {primary:true,submit:true})));
    profile.replaceChildren(statusList([['当前 APN', data.currentApn || (data.connected ? '网络未报告' : '尚未拨号')],
      ['已配置 APN', data.automatic?'自动获取':data.apn || '—']]), form);
  }

  async function refresh() {
    try {
      const data = await call('mobile_network_status');
      if (page.isConnected) draw(data);
    } catch (error) {
      if (!page.isConnected) return;
      radio.replaceChildren(hint(error.message), el('div', {class:'actions'}, button('重新读取', refresh, {icon:'refresh-cw'})));
      profile.replaceChildren();
    }
  }

  radio.append(hint('正在读取移动网络设置…'));
  queueMicrotask(() => { if (page.isConnected) void refresh(); });
  return page;
}
