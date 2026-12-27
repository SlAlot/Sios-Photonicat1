import {el,card,settingRow} from './ui.js';
import {searchInput} from './search-input.js';
import {patchReadings} from './readings.js';
import {networkMatches,normalized} from './network-search.js';

// Index only settings that this device actually renders. A network-level match can
// lead into the modem directory, where the modem's own capabilities decide the tools.
const keywordsByPath=new Map([
  ['internet/cellular','SIM APN 短信 SMS 小区 锁频 信号'],
  ['internet/cellular/dial','APN 移动数据 拨号'],
  ['internet/cellular/sms','SMS 收件箱 验证码 回复 草稿'],
  ['internet/cellular/signal','RSRP RSRQ SINR 信号强度 载波聚合 邻区 SIM 卡 套餐 签约 AMBR'],
  ['internet/cellular/locks','PCI NR-ARFCN EARFCN 频段 锁小区'],
  ['internet/ports','以太网 网线 物理口 Ethernet RJ45 自动识别'],
  ['internet/multiwan','多 WAN 多WAN管理 主备 故障切换 MWAN3'],
  ['internet/aggregation','负载均衡 多线路并行 网速叠加 带宽'],
  ['internet/mode','路由器 有线接入点 AP 管理地址'],
  ['system/about','作者 邮箱 联系方式 版本 内核 主机名 型号 IMEI SN MAC 序列号 SlAlot'],
  ['system/time','timezone NTP UTC 时区 日期 时间 校时'],
  ['system/notifications','通知 提醒 小窗 弹窗 短信 验证码 来电 通话 网线 插拔 历史 通知中心'],
  ['system/appearance','深色 浅色 夜间 主题'],
  ['system/update','OTA 固件升级'],
  ['system/logs','log 排错 日志'],
  ['system/software','APK 软件源 安装 卸载 版本 软件包 应用'],
  ['system/plugins','第三方应用 扩展 服务 插件'],
  ['system/agent','Sios-AI智能助手 AI 智能体 Agent 思考强度 DeepSeek OpenAI Anthropic Claude 微信 ClawBot 记忆 定时提醒 自动化'],
]);

// Search the settings actually rendered by the device.
export function directorySearch(screen, title, initialQuery, remember) {
  if(screen.querySelectorAll(':scope > .card a.setting-row').length<5)return;
  const settingsRow=':is(a,button).setting-row';
  const {root,input:search,clear}=searchInput('搜索'+title+'设置','搜索'+title+'设置','清除搜索',initialQuery);
  const result=el('small',{class:'directory-count',role:'status'});
  const systemIdentity = screen.querySelector(':scope > .system-identity');
  const toolbar=el('div',{class:'directory-search directory-wide',role:'search','data-reading-key':'directory-search'},root,systemIdentity,result);
  const shortcuts=screen.classList.contains('network-index')?card('相关设置'):null;
  if(shortcuts){shortcuts.dataset.readingKey='network-search-results';shortcuts.hidden=true;}
  let resultKey='';
  function filter() {
    const query=normalized(search.value),terms=query.split(/\s+/).filter(Boolean);
    screen.toggleAttribute('data-filtered',!!query);
    const cards=[...screen.querySelectorAll(':scope > .card')].filter(n=>n!==shortcuts);
    const parents=new Map();
    if(shortcuts&&query)for(const group of cards)for(const link of group.querySelectorAll('a.setting-row'))parents.set(link.hash.slice(1),link.querySelector('.setting-title').textContent);
    const deep=shortcuts&&query?networkMatches(search.value,parents):[];
    const replaced=new Set(deep.map(([parent])=>parent));
    for(const [,path] of deep)replaced.add(path);
    if(shortcuts){
      const key=JSON.stringify(deep.map(([parent,path])=>[path,parents.get(parent)]));
      if(key!==resultKey){
        shortcuts.querySelector('.group').replaceChildren(...deep.map(([parent,path,name,icon])=>settingRow(name,'#'+path+'?from=search',icon,'','网络 › '+parents.get(parent))));
        resultKey=key;
      }
      shortcuts.hidden=!deep.length;
    }
    let matches=deep.length;
    for(const card of cards){
      const group=card.querySelector('h2')?.textContent||'';
      let count=0;
      for(const row of card.querySelectorAll(settingsRow)){
        const path=row.hash?.slice(1)||'';
        const searchable=normalized(group+' '+row.textContent+' '+(keywordsByPath.get(path.split('?')[0])||'')).replace(/\s+/g,'');
        const match=!replaced.has(path)&&terms.every(term=>searchable.includes(term));
        row.hidden=!match;
        if(match)count++;
      }
      card.hidden=!!query&&!count;
      matches+=count;
    }
    const identity=screen.querySelector(':scope > .connection-identity');
    if(identity)identity.hidden=!!query;
    clear.hidden=result.hidden=!query;
    const summary=!query?'':matches?'找到 '+matches+' 项设置':'没有匹配的设置';
    if(result.textContent!==summary)result.textContent=summary;
    remember(search.value);
  }
  function reset(){search.value='';filter();search.focus({preventScroll:true});}
  search.addEventListener('input',filter);
  search.addEventListener('keydown',event=>{
    if(event.isComposing||event.keyCode===229||!search.value.trim())return;
    if(event.key==='Escape'){event.preventDefault();reset();}
    if(event.key==='Enter'){
      const rows=screen.querySelectorAll('.card:not([hidden]) '+settingsRow+':not([hidden],:disabled)');
      if(rows.length===1){event.preventDefault();rows[0].click();}
    }
  });
  if(shortcuts)screen.prepend(shortcuts);
  screen.prepend(toolbar);filter();
  screen.refreshDirectory=next=>{
    // Keep keyboard focus, IME composition and current selection in the live input.
    const nextIdentity = next.querySelector(':scope > .system-identity');
    if (systemIdentity && nextIdentity) {
      patchReadings(systemIdentity, nextIdentity);
      nextIdentity.remove();
    }
    if(shortcuts)next.prepend(el('section',{'data-reading-key':'network-search-results'}));
    next.prepend(el('div',{'data-reading-key':'directory-search'}));
    const islands=new Set([toolbar,shortcuts,...screen.querySelectorAll('form')]);
    patchReadings(screen,next,islands);
    filter();
  };
}
