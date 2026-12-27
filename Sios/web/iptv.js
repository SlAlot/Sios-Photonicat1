import {feature} from './features.js';
import {el,card,field,formSection,hint,select,settingsPage,settingRow,statusList} from './ui.js';

const allPorts={lan:'LAN',lan2:'LAN 2',lan3:'LAN 3'};

export function iptvPage(data,route,form){
  const ports=data.ports||['lan2','lan3'];
  const portNames=Object.fromEntries(ports.map(id=>[id,allPorts[id]||id]));
  const origin=route.params.get('from')==='devices'?'?from=devices':'';
  if(route.base==='internet/iptv/setup' && data.supported){
    const enabled=select('enabled',{false:'关闭',true:'开启'},String(data.enabled));
    const port=select('port',portNames,data.port??ports.at(-1));
    const vid=el('input',{name:'vid',type:'number',inputmode:'numeric',min:1,max:4094,step:1,required:true,value:data.vid??'',placeholder:'运营商提供的 VLAN ID'});
    const provider=formSection('运营商线路',feature('swrt')?'请先连接主 Wi-Fi 管理。光猫接 WAN，唯一的 LAN 口将专供机顶盒使用。':'光猫接 WAN，机顶盒接所选 LAN 口。应用后请在机顶盒检查播放。',field('机顶盒端口',port),field('电视 VLAN ID',vid));
    const editor=form('iptv',data,[formSection('机顶盒专口','所选端口只传输电视业务，关闭后恢复到主局域网。',field('启用电视专口',enabled)),provider],()=>enabled.value==='true'?{enabled:true,port:port.value,vid:vid.value}:{enabled:false},'internet/iptv'+origin);
    const update=()=>{const off=enabled.value!=='true';provider.hidden=off;vid.disabled=port.disabled=off;};
    editor.addEventListener('change',update);editor.addEventListener('draftchange',update);update();return settingsPage(card(null,editor));
  }
  const state=data.enabled===true?'已设置':data.enabled===false?'已关闭':'未确认';
  return settingsPage(card('机顶盒专口',statusList([['配置状态',state],...(data.enabled?[
    ['机顶盒端口',portNames[data.port]||'未确认'],['电视 VLAN',data.vid??'未确认']]:[])]),
    data.supported?settingRow('设置电视专口','#internet/iptv/setup'+origin,'iptv-screen','','运营商电视 VLAN 与机顶盒端口'):hint(data.reason||'当前配置无法核实。')),
    card('接线与参数',hint('适用于光猫通过 WAN 传递独立 802.1Q 电视业务的线路。请向运营商确认电视 VLAN ID。'),
      settingRow('有线网络','#internet/wired','ethernet-port','','互联网连接与 WAN 工作方式'),
      settingRow('局域网组播','#internet/multicast','network','','主局域网内的组播转发')));
}
