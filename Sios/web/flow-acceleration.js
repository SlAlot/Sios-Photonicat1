import {supports,writable,feature} from './features.js';
import {badge, button, card, el, field, hint, pageMessage, select, settingsPage} from './ui.js';
import {accelerationHeader, accelerationStats, qosLink} from './hnat-qos.js';

const modes = {off:'关闭', software:'软件流卸载', hardware:'硬件流卸载'};

export function flowAccelerationPage(details, {apply, configure, confirm, call}) {
  const page=settingsPage();
  page.classList.add('acceleration-page');
  let pending=false;

  async function update(control, status, work) {
    if (pending) return;
    pending=true;
    try {
      return await apply(control,status,work);
    } finally {
      pending=false;
    }
  }
  const refresh=()=>button('刷新状态',e=>void update(e.currentTarget,null,async()=>
    draw(await call('flow_acceleration',{}))),{icon:'refresh-cw'});

  function draw(data, error) {
    const open=page.querySelector('.acceleration-stats')?.open || false;
    if (!data?.supported) {
      page.replaceChildren(
        !data && !error
          ? card(null,accelerationHeader('flow-offload','流量卸载','正在查询防火墙流表。'))
          : pageMessage('无法读取硬件加速',error || '设备需要提供 firewall4。',{
              tone:error?'error':'info',action:refresh()
            }));
      return;
    }

    const nicOnly=data.hardware_flow_supported===false || (feature('swrt') && data.hardware_flow_supported!==true);
    const legacy=nicOnly&&data.mode==='hardware';
    const canWrite=writable('flow_acceleration')&&Object.hasOwn(modes,data.mode)&&!!data.revision;
    const choices=nicOnly?{off:modes.off,software:modes.software}:modes;
    const live=nicOnly&&data.running_mode==='hardware'?null:data.running_mode;
    const liveLabel=modes[live] || '待确认';
    const status=el('p',{class:'form-status','aria-live':'polite'});
    const sqm=Boolean(data.sqm_enabled);
    const picker=select('flow_acceleration_mode',choices,legacy?(sqm?'off':'software'):data.mode);
    picker.disabled=!canWrite;
    const save=button('应用',async()=>{
      const next=picker.value;
      if (!canWrite || pending || !Object.hasOwn(choices,next) || next===data.mode || (sqm&&next!=='off')) return;
      if (!await confirm('应用流量卸载模式','防火墙会重新加载，进行中的连接可能短暂中断。','应用')) return;
      await update(save,status,async()=>{
        if (await configure('flow_acceleration',{mode:next,expected:data.mode},data.revision,status))
          draw(await call('flow_acceleration',{}));
      });
    },{primary:true});

    const sync=()=>{save.disabled=!canWrite || !Object.hasOwn(choices,picker.value) || picker.value===data.mode || (sqm&&picker.value!=='off');};
    picker.addEventListener('change',sync);
    sync();
    const qos=data.hnat_qos;
    const stats=accelerationStats(qos,open,live);
    page.replaceChildren(
      card(null,
        accelerationHeader('flow-offload','流量卸载','当前运行模式',badge(liveLabel,live==='hardware'?'good':'')),
        el('form',{class:'acceleration-form',onsubmit:event=>event.preventDefault()},
          field('加速模式',picker),
          el('div',{class:'actions'},refresh(),canWrite?save:null)),
        legacy?hint('旧配置请求了硬件流卸载，当前驱动不支持。应用后才会更新配置。'):null,
        sqm?hint('SQM 已启用。暂停 SQM 后可以开启流量卸载。'):null,
        status),
      nicOnly?card('以太网硬件加速',
        ...((Array.isArray(data.ethernet_offload)?data.ethernet_offload:[]).filter(port=>typeof port?.port==="string").flatMap(port=>
          [['rx','接收校验和'],['tx4','IPv4 发送校验和'],['tx6','IPv6 发送校验和'],['tso','TCP 分段'],['tso6','IPv6 TCP 分段']].map(([k,label])=>
            el('div',{class:'probe-row'},el('span',{},port.port+' · '+label),
              badge(port[k]===true?'已启用':port[k]===false?'未启用':'未知',port[k]===true?'good':''))))),
        hint(data.ethernet_offload?.length?'网卡驱动自动管理这些功能。连接转发使用上方的流量卸载设置。':'暂未读到网卡驱动状态。')):null,
      data.proxy_policy?card('代理与直连',el('div',{class:'probe-row'},
        el('strong',{},'直连流量'),nicOnly?badge(live==='software'&&data.proxy_policy.protected?'软件卸载规则已加载':'未确认卸载规则'):badge(live==='hardware'&&data.proxy_policy.protected?'硬件卸载已启用':'未确认硬件卸载')),
        ...[['openclash','OpenClash'],['passwall','PassWall'],['passwall2','PassWall2']].map(([id,label])=>el('div',{class:'probe-row'},el('span',{},label),el('span',{},data.proxy_policy[id]?'已安装':'未检测到'))),
        hint(nicOnly?'分流规则排除代理标记和隧道流量。':'普通直连可由硬件转发。代理标记和隧道流量交给插件处理，避免跳过分流规则。')):null,
      ...(supports('hnat_qos')&&(qos?.available||data.hnat_qos_error)?[qosLink(qos,data.hnat_qos_error)]:[]),
      ...(stats?[stats]:[]));
  }
  draw(details?.data,details?.error);
  return page;
}
