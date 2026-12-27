import {card,field,formSection,hint,select,settingsPage,settingRow,statusList} from './ui.js';

const modes={off:'关闭',listen:'使用上游查询器',query:'由本机发送查询'};
const state=value=>value===true?'已开启':value===false?'已关闭':'未确认';

export function multicastPage(data,route,form){
  if(route.base==='internet/multicast/setup' && data.supported){
    const mode=select('mode',modes,data.mode);
    const explanation=hint('');
    const guidance={off:'网桥按默认方式转发组播流量。',listen:'适合局域网已有查询器时使用。网桥根据订阅记录转发组播流量。',query:'适合局域网缺少查询器时使用。本机定期询问设备仍在接收哪些组播。'};
    const update=()=>{explanation.textContent=guidance[mode.value];};
    mode.addEventListener('change',update);update();
    return settingsPage(card(null,form('multicast',data,[formSection('主网桥转发方式','仅影响主局域网内的组播转发。应用期间设备可能短暂重连。',field('组播方式',mode),explanation)],undefined,'internet/multicast')));
  }
  return settingsPage(card('局域网组播',
    data.supported?settingRow('调整组播方式','#internet/multicast/setup','sliders-horizontal',modes[data.mode]):hint(data.reason||'暂时无法管理主网桥组播。'),
    hint('用于局域网内的电视直播、影音接收等组播流量。运营商线路标签可在有线上网配置中查看。')),
    card('网桥运行状态',statusList([['IGMP 侦听',state(data.snooping)],['本机查询器',state(data.querier)]])));
}
