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

    const live=data.running_mode;
    const liveLabel=modes[live] || '待确认';
    const status=el('p',{class:'form-status','aria-live':'polite'});
    const sqm=Boolean(data.sqm_enabled);
    const picker=select('flow_acceleration_mode',modes,data.mode);
    const save=button('应用',async()=>{
      const next=picker.value;
      if (pending || !Object.hasOwn(modes,next) || next===data.mode || (sqm&&next!=='off')) return;
      if (!await confirm('应用流量卸载模式','防火墙会重新加载，进行中的连接可能短暂中断。','应用')) return;
      await update(save,status,async()=>{
        if (await configure('flow_acceleration',{mode:next,expected:data.mode},data.revision,status))
          draw(await call('flow_acceleration',{}));
      });
    },{primary:true});

    const sync=()=>{save.disabled=picker.value===data.mode || (sqm&&picker.value!=='off');};
    picker.addEventListener('change',sync);
    sync();
    const qos=data.hnat_qos;
    const stats=accelerationStats(qos,open,live);
    page.replaceChildren(
      card(null,
        accelerationHeader('flow-offload','流量卸载','当前运行模式',badge(liveLabel,live==='hardware'?'good':'')),
        el('form',{class:'acceleration-form',onsubmit:event=>event.preventDefault()},
          field('加速模式',picker),
          el('div',{class:'actions'},refresh(),save)),
        sqm?hint('SQM 已启用。暂停 SQM 后可以开启流量卸载。'):null,
        status),
      data.proxy_policy?card('代理与直连',el('div',{class:'probe-row'},
        el('strong',{},'直连流量'),badge(live==='hardware'&&data.proxy_policy.protected?'硬件卸载已启用':'未确认硬件卸载')),
        ...[['openclash','OpenClash'],['passwall','PassWall'],['passwall2','PassWall2']].map(([id,label])=>el('div',{class:'probe-row'},el('span',{},label),el('span',{},data.proxy_policy[id]?'已安装':'未检测到'))),
        hint('普通直连可由硬件转发。代理标记和隧道流量交给插件处理，避免跳过分流规则。')):null,
      qosLink(qos,data.hnat_qos_error),
      ...(stats?[stats]:[]));
  }
  draw(details?.data,details?.error);
  return page;
}
