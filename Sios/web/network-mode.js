import {feature} from './features.js';
import {button, card, el, hint, settingsPage, settingRow, statusList} from './ui.js';

const services = {server:'本机提供', disabled:'关闭', relay:'中继', hybrid:'混合'};

function wiringState(carrier) {
  if (carrier === true) return '已接入网线';
  return carrier === false ? '未连接' : '未读到';
}

function setup(data, accessPoint, address, {apply, configure, refresh}) {
  const settings = data.ap;
  const target = accessPoint ? 'router' : 'ap';
  const status = el('p', {class:'form-status', role:'status'});
  const rows = accessPoint
    ? [['当前管理地址', address], ['恢复后的管理地址', settings.return_address || '待核对']]
    : [['WAN/LAN 接线', wiringState(settings.port_carrier)], ['管理地址来源', '上游 DHCP'], ['网桥 MAC', settings.bridge_mac || '未读到']];
  const summary = Array.isArray(settings.summary) && settings.summary.length
    ? el('details', {class:'mode-summary'}, el('summary', {}, '查看变更摘要'),
      el('ul', {}, settings.summary.map(line => el('li', {}, line)))) : null;
  const action = button('应用', () => apply(action, status, async () => {
    if (await configure('access_point', {target}, data.revision, status)) await refresh();
  }), {primary:true});
  const reason = settings.reason || (!settings.allowed ? '此账号仅可查看工作模式。' :
    !accessPoint && settings.port_carrier !== true ? '请将上游路由器的 LAN 口接到本机 WAN/LAN 口。' : '');
  const workflow = card(accessPoint ? '恢复路由器模式' : '切换为有线接入点', statusList(rows),
    reason ? el('p', {class:'mode-notice'}, reason) : null,
    data.can_switch ? null : summary,
    el('div', {class:'mode-actions'}, button('重新检查', refresh), data.can_switch ? action : null), status);
  workflow.dataset.operation = 'network';
  const steps = accessPoint ? [
    '用网线连接本机 LAN 口。',
    '应用后更新电脑的网络租约，再打开恢复后的管理地址。',
    '用原账号登录 Sios，查看设备当前状态。'
  ] : [
    '管理电脑连接本机 LAN 口。只用一根网线连接上游，另备可用的管理链路。',
    '在上游路由器的 DHCP 租约中，按网桥 MAC 找到 Sios 的新地址。',
    feature('swrt')?'通过上游路由器分配的私网 IPv4 地址登录 Sios。':'在新地址打开 /sios/，用原账号登录。'
  ];
  return settingsPage(workflow, card('如何重新连接', el('ol', {class:'mode-steps'}, steps.map(step => el('li', {}, step))),
    hint('应用后不自动回滚。请先记下接线和重新连接方法。')));
}

export function networkModePage(data, route, actions) {
  const accessPoint = data.role === 'ap_config';
  const role = accessPoint ? '有线接入点（AP）' : data.role === 'router_config' ? '路由器配置' : '无法确认';
  const address = data.addresses?.join('、') || '未读到';
  if (route.base === 'internet/mode/setup' && data.ap) return setup(data, accessPoint, address, actions);
  const settings = data.ap ? settingRow(accessPoint ? '恢复路由器模式' : '有线接入点（AP）', '#internet/mode/setup', 'router', '',
    accessPoint ? '查看恢复地址与接线步骤' : '使用上游路由器分配地址和提供上网') : statusList([['整机切换', '暂不可用']]);
  const cards = [card('当前配置', statusList([['网络角色', role], ['管理 IPv4 地址', address]]), settings),
    card('主网地址服务', statusList([['DHCPv4', services[data.dhcp4] || '未确认'], ['IPv6 路由通告', services[data.ra] || '未确认'],
      ['DHCPv6', services[data.dhcp6] || '未确认']]))];
  if (!accessPoint) cards.push(card('相关设置', settingRow('WAN/LAN 网口设置', '#internet/ports', 'ethernet-port'),
    settingRow('LAN 与 DHCP', '#internet/lan', 'lan-dhcp'), settingRow('IPv6 地址分配', '#internet/ipv6/lan', 'ipv6-globe')));
  return settingsPage(...cards);
}
