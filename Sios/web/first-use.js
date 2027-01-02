import {feature} from './features.js';
import {el,icon,button,card,field,hint,passwordField,settingsPage,statusList} from './ui.js';
import {networkLabel} from './network-label.js';
import {wifiInputErrors} from './validation.js';
import {foldMotion,reducedMotion} from './motion.js';

const steps=[
  ['连接','欢迎使用 Sios','先检查上网连接，再设置 Wi-Fi 和管理密码。离线也可以继续。'],
  ['无线','设置 Wi-Fi','可沿用当前设置，修改后请重新连接。'],
  ['安全','设置管理密码','管理员密码用于 Sios、LuCI 和 SSH，请与 Wi-Fi 密码分开设置。'],
  ['确认','确认网络设置','确认网络名称，完成后进入 Sios。'],
];
const wifiJob='sios-onboarding-wifi';
const resumeAdmin='sios-onboarding-admin-resume';
function readLocal(key){try{return JSON.parse(sessionStorage.getItem(key));}catch{return null;}}
function storeLocal(key,value){try{if(value==null)sessionStorage.removeItem(key);else sessionStorage.setItem(key,JSON.stringify(value));}catch{}}
function checkNewPassword(input,status){
  const value=input.value;
  const tooLong=new TextEncoder().encode(value).length>256;
  if(value && !tooLong && !/\p{Cc}/u.test(value))return true;
  status.textContent=!value?'请输入新密码。':tooLong?'密码超过设备支持的 256 字节。':'密码不能包含控制字符。';
  input.focus();return false;
}
function secretField(label,autocomplete,maxlength){
  const input=el('input',{type:'password','aria-label':label,autocomplete,maxlength});
  const wrapper=passwordField(input,'显示或隐藏'+label);
  return {input,row:field(label,wrapper),clear(){input.value='';wrapper.hide();}};
}
function guideNote(title,text){return el('div',{class:'guide-note'},el('strong',{},title),el('p',{},text));}

function guideSwitch(title,detail,changed){
  const toggle=button(title,()=>changed(toggle.getAttribute('aria-checked')!=='true'));
  toggle.className='ios-switch';
  toggle.setAttribute('role','switch');
  toggle.setAttribute('aria-label',title);
  toggle.setAttribute('aria-checked','false');
  toggle.replaceChildren(el('span',{class:'switch-track','aria-hidden':'true'},el('span')));
  const label=el('div',{class:'switch-copy'},el('strong',{},title),hint(detail));
  return {toggle,row:el('div',{class:'switch-row guide-panel'},label,toggle)};
}

function networkGlyph(name){
  const paths={
    sim:'M4 20V4Q4 2 6 2H14L20 8V20Q20 22 18 22H6Q4 22 4 20Z M8 12H16V18H8Z M12 12V18',
    signal:'M12 21V10 M13.5 9.5a1.5 1.5 0 1 1-3 0 1.5 1.5 0 1 1 3 0 M8 5.5a5.7 5.7 0 0 0 0 8 M16 5.5a5.7 5.7 0 0 1 0 8 M5 2.5a10 10 0 0 0 0 14 M19 2.5a10 10 0 0 1 0 14',
    globe:'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0 M2 12H22 M12 2C6 7 6 17 12 22C18 17 18 7 12 2Z'
  };
  const svg=document.createElementNS('http://www.w3.org/2000/svg','svg');
  svg.setAttribute('viewBox','0 0 24 24');
  svg.setAttribute('aria-hidden','true');
  const path=document.createElementNS(svg.namespaceURI,'path');
  path.setAttribute('d',paths[name]);
  svg.append(path);
  return svg;
}

function connectionStep({data,call,configure,apply,outlet}){
  const body=el('div',{class:'guide-stack'});
  const facts=el('div',{class:'guide-panel guide-network','aria-live':'polite'});
  const work=el('div',{class:'guide-stack'});
  const status=outlet();
  function show(snapshot,internet='尚未检测'){
    const radio=snapshot?.radio;
    const tech=radio?.stale===false?networkLabel(radio):'';
    facts.replaceChildren(statusList([
       [[networkGlyph('sim'),'SIM 卡'],tech?'已识别':'暂未确认'],
      [[networkGlyph('signal'),'蜂窝网络'],tech?[radio.operator,tech].filter(Boolean).join(' · '):'暂未读取到注册状态'],
      [[networkGlyph('globe'),'互联网'],el('div',{class:'guide-probe'},el('span',{},internet),refresh)],
    ]));
  }
  const refresh=button('检查连接',()=>apply(refresh,status,async()=>{
    const [fresh,first]=await Promise.all([call('overview'),probe('ipv4')]);
    async function probe(id){
      try{return await call('diagnostic_run',{id});}
      catch(error){
        if(error.code==='session')throw error;
        return {outcome:error.code==='busy'?'busy':'tool_error'};
      }
    }
    let result=first, family='IPv4';
    if(!result.passed&&['timeout','no_reply'].includes(result.outcome)&&refresh.isConnected){
      result=await probe('alternate');
    }
    if(!result.passed&&fresh.routes?.ipv6&&['timeout','no_reply','unreachable'].includes(result.outcome)&&refresh.isConnected){
      const ipv6=await probe('ipv6');
      if(ipv6.passed){result=ipv6;family='IPv6';}
    }
    if(!refresh.isConnected)return;
    const message=result.passed
      ?family+(result.loss_pct>0?' 丢包 '+result.loss_pct+'%':' 已连通')
      :result.outcome==='busy'?'检测正在进行':result.outcome==='tool_error'?'检测工具不可用':'连通性未确认';
    show(fresh,message);
    status.textContent='';
  }),{icon:'refresh-cw'});
  show(data);
  body.append(facts,work,status);
  if(data?.radio?.modemId){
    void call('cellular',{modem:data.radio.modemId}).then(({profile})=>{
      if(!profile?.can_apply||!profile.revision||!['ip','ipv6','ipv4v6'].includes(profile.pdp))return;
      const apn=el('input',{name:'apn',maxlength:100,autocapitalize:'none',spellcheck:false,placeholder:'留空使用自动 APN'});
      apn.value=profile.apn||'';
      const result=outlet();
      const save=button('应用 APN',()=>{},{submit:true});
      const form=el('form',{class:'guide-form guide-panel','data-operation':'onboarding-apn',hidden:true},field('运营商 APN',apn),
        hint('应用后蜂窝连接可能重新建立。留空可恢复自动配置。'),el('div',{class:'guide-form-actions'},save),result);
      const animateForm=foldMotion(form);
      const {row,toggle}=guideSwitch('APN 设置',profile.apn?'当前使用手动 APN':'当前使用自动 APN',open=>{
        toggle.setAttribute('aria-checked',String(open));
        animateForm(open);
      });
      let revision=profile.revision;
      form.addEventListener('submit',event=>{
        event.preventDefault();
        void apply(save,result,async()=>{
          apn.disabled=true;
          try{
            const submitted=apn.value.trim();
            const saved=await configure('modem_profile',{section:profile.section,apn:submitted,pdp:profile.pdp},revision,result);
            if(!saved)return;
            const {profile:fresh}=await call('cellular',{modem:profile.section});
            if(!fresh?.revision||(fresh.apn||'')!==submitted)throw new Error('APN 设置未确认，请重新读取后再操作。');
            revision=fresh.revision;
            row.querySelector('p').textContent=submitted?'当前使用手动 APN':'当前使用自动 APN';
          }finally{apn.disabled=false;}
        });
      });
      work.replaceChildren(row,form);
    }).catch(()=>{});
  }
  return body;
}

function wifiStep({call,apply,configure,confirm,outlet,reload,setPrimary}){
  const body=el('div',{class:'guide-stack'},hint('正在读取无线配置…'));
  setPrimary('沿用当前 Wi-Fi 并继续',true);
  const names={'2g':'2.4 GHz','5g':'5 GHz'};
  async function view(){
    const all=await call('wireless');
    const rows=Object.keys(names).flatMap(band=>{
      const matches=all.filter(row=>row.band===band);
      return matches.length===1&&matches[0].editable&&!matches[0].repeater_reserved&&matches[0].section&&matches[0].revision&&matches[0].config_revision?matches:[];
    });
    const pending=readLocal(wifiJob);
    if(!rows.length&&!pending){
      body.replaceChildren(guideNote('暂无可编辑的主 Wi-Fi','可以沿用当前设置。完成后，可在「无线」查看设备支持的频段。'));
      setPrimary('沿用当前设置并继续');
      return;
    }
    const status=outlet();
    let verified=false, needsRead=false;
    let combined=rows.length===2&&rows.every(row=>row.paired);
    const initiallyCombined=combined;
    let canUnify=rows.length===2&&rows.every(row=>row.enabled===true);
    if(rows.length===1&&rows[0].paired){
      canUnify=false;
      if(!pending){
        body.replaceChildren(guideNote('无法同时编辑已合一的频段','当前双频配置不完整。请重新读取，或沿用现有设置。'),button('重新读取',reload));
        setPrimary('沿用当前 Wi-Fi 并继续');
        return;
      }
    }
    const editor=el('div',{class:'guide-bands'});
    const check=button('重新连接后核对',()=>apply(check,status,verify),{icon:'refresh-cw'});
    const reread=button('重新读取配置',reload,{icon:'refresh-cw'});
    const save=button('应用 Wi-Fi',()=>{},{primary:true,submit:true});
    save.hidden=true;
    const {toggle,row:switchRow}=guideSwitch('双频合一',canUnify?'2.4 GHz 和 5 GHz 共用名称和密码':'需两个主 Wi-Fi 频段均开启',value=>{
      combined=value;
      if(value&&!sharedEdited){
        shared.ssid.value=independent[0].ssid.value;
        shared.key.clear();
      }
      paint();
      availability();
    });
    function fields(label,caption,name){
      const ssid=el('input',{maxlength:32,required:true,autocapitalize:'none',spellcheck:false});
      ssid.value=name||'';
      const key=secretField('Wi-Fi 密码','new-password',63);
      key.input.placeholder='留空保留已有密码';
      const ssidField=field('网络名称',ssid);
      const group=el('section',{class:'guide-panel guide-band'},el('div',{class:'guide-band-title'},el('h3',{},label),el('small',{},caption)),ssidField,key.row);
      return {group,ssid,key};
    }
    const independent=rows.map(row=>{
      const item=fields(names[row.band],row.band==='2g'?'覆盖更远':'近距离高速',row.ssid);
      if(row.security==='none')item.key.input.placeholder='当前未加密，请设置密码';
      return item;
    });
    const shared=fields('统一 Wi-Fi','2.4 + 5 GHz',rows[0]?.ssid);
    let sharedEdited=false;
    if(combined&&independent[1]){
      const base=independent[0].ssid.value;
      const suffix='-5G';
      const trimmed=Array.from(base);
      while(new TextEncoder().encode(trimmed.join('')+suffix).length>32)trimmed.pop();
      independent[1].ssid.value=trimmed.join('')+suffix;
    }
    shared.group.addEventListener('input',()=>{sharedEdited=true;});
    const openBands=rows.filter(row=>row.security==='none').map(row=>names[row.band]);
    if(openBands.length)shared.key.input.placeholder='请设置共用密码';
    const passwordHint=hint(openBands.length?'沿用当前设置会保留免密网络。':'留空保留原密码，新密码需 8–63 字节。');
    const form=el('form',{class:'guide-form','data-operation':'onboarding-wifi'},
      ...(openBands.length?[guideNote(openBands.join('、')+' 尚未设置 Wi-Fi 密码',
        '启用后，附近的人可以直接连接。建议现在设置 8–63 字节的无线密码，并在下一步设置独立的管理密码。')]:[]),
      switchRow,editor,
      passwordHint,
      el('div',{class:'guide-form-actions'},save,check,reread),status);
    form.addEventListener('input',availability);
    function paint(){
      toggle.setAttribute('aria-checked',String(combined));
      editor.replaceChildren(...(combined?[shared.group]:independent.map(item=>item.group)));
      editor.classList.toggle('paired',combined);
    }
    function availability(){
      const waiting=!!readLocal(wifiJob),working=!!form.dataset.working;
      toggle.setAttribute('aria-busy', String((waiting || working) && canUnify && !verified && !needsRead));
      toggle.disabled=!canUnify||waiting||verified||working||needsRead;
      for(const item of [...independent,shared])item.ssid.disabled=item.key.input.disabled=waiting||verified||working||needsRead;
      save.disabled=!rows.length||waiting||verified||working||needsRead;
      check.hidden=!waiting;
      reread.hidden=waiting||!verified&&!needsRead&&!!rows.length;
      const changed=!verified&&(combined!==initiallyCombined||(combined?[shared]:independent).some((item,i)=>
        item.ssid.value!==(rows[i]?.ssid||'')||item.key.input.value));
      setPrimary(verified?'继续到管理密码':changed?'应用 Wi-Fi':'沿用当前 Wi-Fi 并继续',
        waiting||working||needsRead,changed?()=>form.requestSubmit(save):null);
    }
    form.refreshAvailability=availability;
    async function verify(){
      const job=readLocal(wifiJob);
      if(!job)return;
      let task;
      try{task=await call('config_status',{id:job.id});}
      catch(error){
        if(error.code!=='not_found')throw error;
        storeLocal(wifiJob,null);
        needsRead=true;
        availability();
        throw new Error('未找到原任务。请重新读取 Wi-Fi，并用新密码连接核对。');
      }
      if(task.state==='applying'){status.textContent='仍在应用，请稍后重新核对。';return;}
      const fresh=await call('wireless');
      const expected=job.profiles||job.sections.map(section=>({section,ssid:job.ssid,security:job.security}));
      const observed=expected.map(entry=>fresh.find(row=>row.section===entry.section));
      const matches=observed.every((row,i)=>row?.ssid===expected[i].ssid&&row.security===expected[i].security && ((!Object.hasOwn(row,'has_key') && task.state!=='unverified') || ['none','owe'].includes(row.security) || row.has_key===true));
      storeLocal(wifiJob,null);
      needsRead=!['applied','saved','unverified'].includes(task.state)||!matches;
      verified=!needsRead;
      if(verified&&openBands.length&&rows.every(row=>fresh.some(item=>item.section===row.section&&item.security&&item.security!=='none'))){
        form.querySelector('.guide-note')?.remove();
        passwordHint.textContent='请使用新密码连接 Wi-Fi。';
        for(const item of [...independent,shared])item.key.input.placeholder='已设置密码';
      }
      availability();
      if(needsRead){
        throw new Error((task.message||'无线配置未按预期应用。')+' 请重新读取配置后再继续。');
      }
      status.textContent=task.state==='applied'?'已核对无线配置。':'配置已读回。如果无线尚未上线，请使用新密码重新连接验证。';
    }
    form.addEventListener('submit',event=>{
      event.preventDefault();
      if(save.disabled||readLocal(wifiJob))return;
      const freshPair=combined&&!rows.every(row=>row.paired);
      const commonSecurity=rows[0]?.security==='none'?'psk2':rows[0]?.security;
      const profiles=rows.map((row,i)=>{
        const source=combined?shared:independent[i];
        return {section:row.section,revision:row.revision,ssid:source.ssid.value.trim(),
          security:combined?commonSecurity:row.security==='none'?'psk2':row.security,key:source.key.input.value};
      });
      for(const [i,profile] of profiles.entries()){
        const errors=wifiInputErrors({...profile,previousSecurity:rows[i].security});
        if(errors.ssid||errors.key||freshPair&&!profile.key){status.textContent=errors.ssid||errors.key||'启用双频合一时，请设置共用密码。';return;}
      }
      if(!combined&&profiles.length===2&&profiles[0].ssid===profiles[1].ssid){status.textContent='分开设置时，请为两个频段使用不同的名称。';return;}
      void apply(save,status,async()=>{
        form.dataset.working='1';availability();
        try{
          const names=profiles.map(item=>item.ssid);
          const networkNames=[...new Set(names)].join('、');
          if(!await confirm('应用 Wi-Fi 设置？',`无线可能短暂断开。断开后请连接 ${networkNames}，再回到本页核对。`,'应用设置')||!form.isConnected){status.textContent='';return;}
          try{
            await configure('wifi',{profiles,unified:combined},rows[0].config_revision,status,{onStart:id=>{
              storeLocal(wifiJob,{id,profiles:profiles.map(({section,ssid,security})=>({section,ssid,security}))});
              [...independent,shared].forEach(item=>item.key.clear());
            }});
          }catch(error){
            if(!['offline','rpc','session','unavailable'].includes(error.code))storeLocal(wifiJob,null);
            throw error;
          }
          await verify();
        }finally{delete form.dataset.working;availability();}
      });
    });
    paint();availability();body.replaceChildren(form);
    if(pending)void apply(check,status,verify);
  }
  void view().catch(error=>body.replaceChildren(hint(error.message),button('重试读取',reload)));
  return body;
}

function adminStep({call,outlet,apply,confirm,next,logout,endSession,required,reload,setPrimary}){
  if(required)setPrimary('保存并重新登录',true);
  const body=el('div',{class:'guide-stack'});
  const workspace=el('div',{class:'guide-stack'},hint('正在读取管理员账号…'));body.append(workspace);
  const resign=async()=>{
    storeLocal(resumeAdmin,true);
    await next(4,{paint:false,passwordMode:'configured'});
    await logout().catch(()=>{});
    endSession('管理员密码已更新。Sios 与 LuCI 都使用新密码。请重新登录以继续首次设置。');
  };
  void call('admin_info').then(info=>{
    if(!info.editable){workspace.replaceChildren(hint(required?'请使用本机管理员账号登录并完成设置。':'当前账号没有修改密码的权限。'));return;}
    const current=secretField('当前管理员密码','current-password',512);
    const password=secretField('新管理员密码','new-password',256);
    const repeat=secretField('确认管理员密码','new-password',256);
    password.input.required=repeat.input.required=true;
    const save=button('保存并重新登录',()=>{},{primary:true,submit:true}),status=outlet();
    const blank=info.password_state==='blank';
    const existing=info.password_state==='configured';
    const keep=button(blank?'保留空密码':'沿用当前密码',event=>apply(event.currentTarget,status,async()=>{
      if(blank&&!await confirm('保留出厂空密码？','登录 Sios 和 LuCI 时密码都留空。任何能访问管理后台的人都可能登录，建议设置密码。','确认保留空密码')){status.textContent='';return;}
      await next(4,{passwordMode:blank?'blank':'configured'});
    }));
    keep.hidden=!required||(!blank&&!existing);
    const form=el('form',{class:'guide-form','data-operation':'admin-change'},
      el('div',{class:'guide-panel guide-form'},
        el('p',{class:'guide-account-label'},'管理员账号',el('strong',{},info.username)),blank?null:current.row,
        el('div',{class:'guide-passwords'},password.row,repeat.row)),
      blank?hint('当前管理员密码为空，建议设置密码以保护管理后台。'):null,
      el('div',{class:'guide-form-actions'},save,keep),status);
    function lockForm(){for(const input of [current.input,password.input,repeat.input])input.disabled=true;}
    let changed=readLocal(resumeAdmin)===true;
    if(changed){lockForm();keep.hidden=true;save.textContent='重新登录并继续';}
    save.hidden=true;
    const updateAction=()=>{
      const editing=required||changed||[current,password,repeat].some(field=>Boolean(field.input.value));
      setPrimary(editing?save.textContent:'暂不修改',false,editing?()=>form.requestSubmit(save):null);
    };
    form.addEventListener('input',updateAction);
    form.addEventListener('change',updateAction);
    updateAction();
    form.addEventListener('submit',event=>{
      event.preventDefault();
      if(changed){apply(save,status,resign);return;}
      if(password.input.value!==repeat.input.value){status.textContent='两次输入的新密码不同。';repeat.input.focus();return;}
      if(!checkNewPassword(password.input,status))return;
      apply(save,status,async()=>{
        if(!await confirm('更新管理员密码？','保存后需要用新密码重新登录，登录成功后将继续引导。','确认更新')||!form.isConnected){status.textContent='';return;}
        const args={action:'password',current:blank?'':current.input.value,value:password.input.value};
        [current,password,repeat].forEach(secret=>secret.clear());
        const reply=await call('admin_change',args).catch(error=>{
          if(['offline','rpc','unconfirmed'].includes(error.code))throw new Error('未能确认改密结果。请用新密码登录验证，不要重复提交。');
          throw error;
        }).finally(updateAction);
        if(!reply?.changed)throw new Error('未能确认改密，请重新检查。');
        changed=true;lockForm();keep.hidden=true;save.textContent='重新登录并继续';updateAction();await resign();
      });
    });workspace.replaceChildren(form);
  }).catch(error=>workspace.replaceChildren(hint(error.message),button('重新读取账号',reload)));
  return body;
}

function panelHelp(...items){
  const content=el('div',{class:'guide-help',id:'guide-panel-help',inert:true},
    el('div',{},el('div',{class:'guide-help-inner'},items)));
  const toggle=el('button',{class:'guide-disclosure',type:'button','aria-expanded':'false','aria-controls':content.id},
    '连接网络面板小程序',icon('chevron-right'));
  toggle.addEventListener('click',()=>{
    const open=toggle.getAttribute('aria-expanded')!=='true';
    toggle.setAttribute('aria-expanded',String(open));
    content.inert=!open;
  });
  return el('section',{class:'guide-panel guide-feature'},toggle,content);
}

function miniStep({call,outlet,panelAvailable}){
  const address=el('input',{type:'text',class:'guide-address',readonly:true,'aria-label':'小程序网关地址'});
  const status=outlet();
  const copy=button('复制地址',async()=>{
    try{await navigator.clipboard.writeText(address.value);status.textContent='已复制网关地址。';}
    catch{address.focus();address.select();status.textContent='请复制已选中的地址。';}
  },{icon:'copy'});
  const panelAddress=host=>`${host.includes(':')&&!host.startsWith('[')?`[${host}]`:host}:1117`;
  address.value=panelAddress(location.hostname);
  const account=el('span',{},'与登录 Sios 时相同');
  const pairingNote=el('p',{},'密码填写登录 Sios 使用的管理员密码，然后点「连接」。');
  const update=async()=>{
    const [lan,admin]=await Promise.all([call('lan').catch(()=>null),call('admin_info').catch(()=>null)]);
    if(lan?.ipaddr)address.value=panelAddress(lan.ipaddr);
    if(admin?.username)account.textContent=admin.username;
    if(!integratedSetup()&&admin?.password_state==='blank')pairingNote.textContent='目前保留空密码。当前版本的小程序要求填写管理员密码；要连接小程序，请先完成引导，再到「系统 → 管理账号」设置密码。';
  };
  void update();
  const summary=el('div',{class:'guide-panel'},hint('正在读取当前 Wi-Fi 设置…'));
  void call('wireless').then(rows=>{
    const labels={'2g':'2.4 GHz','5g':'5 GHz','6g':'6 GHz'};
    const profiles=rows.filter(row=>labels[row.band]&&row.ssid&&!row.repeater_reserved);
    if(profiles.length>1&&profiles.every(row=>row.paired))summary.replaceChildren(statusList([['双频合一',profiles[0].ssid]]));
    else summary.replaceChildren(profiles.length?statusList(profiles.map(row=>[labels[row.band],row.ssid])):hint('暂无可显示的 Wi-Fi 名称。'));
  }).catch(()=>summary.replaceChildren(hint('暂时无法核对 Wi-Fi 名称。')));
  return el('div',{class:'guide-stack'},summary,
    panelHelp(el('ol',{class:'guide-instructions'},
      el('li',{},el('strong',{},'打开网络面板小程序'),el('p',{},'在微信搜索「网络面板」，打开小程序的连接页面。')),
      el('li',{},el('strong',{},'设备厂商选择 OpenWrt'),el('p',{},'将下方地址填入「设备地址」，保留端口 1117。'),
        el('div',{class:'guide-copy'},address,copy),status),
      el('li',{},el('strong',{},'填写管理员账号和密码'),el('p',{},'账号：',account),pairingNote)),
    !integratedSetup() && panelAvailable===false
      ?guideNote('尚未检测到网络面板后端','小程序需要路由器上的 wlmb-server 服务。可以先完成 Sios 引导，再检查插件是否已安装并运行。')
      :hint('请保持手机连接这台路由器的 Wi-Fi。')),
    guideNote('网络备份','同时使用蜂窝和宽带时，可在「网络 → 网络备份」设置主线路和备用顺序。'));
}

const integratedSetup = () => feature('integrated');

export function guidePage(data,deps){
  let deviceStep=deps.initialStep||0, index=deviceStep||1;
  const required=Boolean(deviceStep);
  if(!deviceStep&&readLocal(resumeAdmin))index=4;
  const page=el('div',{class:'first-use-guide'});
  const stepItems=steps.map(([label],i)=>el('li',{'aria-label':(i+1)+' · '+label},el('span',{class:'sr-only'},label)));
  const progress=el('ol',{class:'guide-progress',role:'list','aria-label':'设置步骤'},stepItems);
  const body=el('section',{class:'guide-body','aria-labelledby':'guide-step-title'});
  const actions=el('div',{class:'guide-actions','data-operation':'setup-progress'});
  const toolbar=el('div',{class:'guide-toolbar'});
  page.append(toolbar,el('div',{class:'guide-stage'},body),actions);
  const status=deps.outlet();
  let stepMotion,advancing=false,blocked=false,submitDraft=null,activeStep;
  const action=button('',event=>move(event,index===4?0:index+1),{primary:true});
  actions.append(el('span'),progress,action);
  // apply() restores the clicked button on completion. Respect the next step's lock.
  actions.refreshAvailability=()=>{action.disabled=blocked||action.hasAttribute('data-pending');};
  function move(event,step){
    if(advancing||page.querySelector('[data-pending]')||index===2&&readLocal(wifiJob))return;
    if(event.currentTarget===action&&submitDraft){submitDraft();return;}
    deps.apply(event.currentTarget,status,async()=>{
      advancing=true;
      try{await next(step);}finally{advancing=false;}
    });
  }
  page.dispose=()=>{stepMotion?.cancel();stepMotion=null;};
  async function next(step,{paint:repaint=true,passwordMode}={}){
    if(deviceStep){
      const result=await deps.call('setup_progress',{expected:String(deviceStep),step:String(step),...(passwordMode?{password_mode:passwordMode}:{})});
      if(result?.step!==step)throw new Error('设备未确认引导进度，请重试。');
      deviceStep=step;
    }
    if(step===0){
      storeLocal(wifiJob,null);storeLocal(resumeAdmin,null);
      if(deps.onFinish)await deps.onFinish();else location.replace('#overview');
      return;
    }
    if(step!==3&&step!==4)storeLocal(resumeAdmin,null);
    const direction=Math.sign(step-index);
    index=step;
    if(repaint&&page.isConnected)paint(direction);
  }
  function paint(direction=0){
    page.dispose();
    if(index===4)storeLocal(resumeAdmin,null);
    const [,title,description]=steps[index-1];
    page.dataset.step=index;
    const heading=el('h1',{tabindex:'-1',id:'guide-step-title'},title);
    stepItems.forEach((item,i)=>{
      item.classList.toggle('passed',i+1<index);
      if(i+1===index)item.setAttribute('aria-current','step');
      else item.removeAttribute('aria-current');
    });
    const label=['继续','沿用当前 Wi-Fi 并继续','暂不修改',required?'进入 Sios':'完成引导'][index-1];
    // The user can leave this step while the request is in flight.
    function setPrimary(text,disabled=false,submit=null){
      if(activeStep!==setPrimary)return;
      if(action.textContent!==text)action.textContent=text;
      blocked=disabled;
      submitDraft=submit;
      actions.refreshAvailability();
    }
    activeStep=setPrimary;
    setPrimary(label);
    toolbar.replaceChildren(index>1?button('上一步',event=>move(event,index-1)):el('span'),
      el('span',{},'第 '+index+' 步，共 4 步'),required?el('span'):button('退出引导',event=>move(event,0)));
    const renderStep=[connectionStep,wifiStep,adminStep,miniStep][index-1];
    status.textContent='';
    body.replaceChildren(el('header',{class:'guide-step-heading'},el('span',{class:'guide-symbol','aria-hidden':'true'},index===1?el('span',{class:'guide-logo'}):icon(['','wifi','lock','check'][index-1])),el('div',{},heading,el('p',{},description))),
      renderStep({...deps,data,next,required,setPrimary,panelAvailable:data?.wlmb_available}),status);
    if(direction){
      if(page.getBoundingClientRect().top<(document.querySelector('.app-header')?.getBoundingClientRect().bottom ?? 0))window.scrollTo({top:0,behavior:'instant'});
      heading.focus({preventScroll:true});
      if(!reducedMotion.matches&&!document.hidden&&body.animate){
        stepMotion=body.animate([{opacity:0,transform:'translateX('+direction*Math.min(48,page.clientWidth*.08)+'px)'},{opacity:1,transform:'none'}],
          {duration:330,easing:'cubic-bezier(.22,.72,.25,1)'});
      }
    }
  }
  paint();return page;
}

export function accountPage(info,{call,apply,outlet,endSession,logout}) {
  if (!info.editable) return settingsPage(card('管理员密码',hint('当前账号没有修改管理员密码的权限。')));
  const blank = info.password_state === 'blank';
  const form = el('form',{class:'account-form','data-operation':'admin-change'});
  const current = secretField('当前管理员密码','current-password',512);
  const next = secretField('新密码','new-password',256);
  const repeat = secretField('确认新密码','new-password',256);
  current.input.required = info.password_state === 'configured';
  next.input.required = repeat.input.required = true;
  const save = button(blank?'设置密码':'保存新密码',()=>{},{primary:true,submit:true});
  const status = outlet();
  form.append(
    statusList([['系统账号','root']]),
    blank?guideNote('管理员密码为空','请尽快设置管理员密码。'):current.row,
    next.row,repeat.row,
    hint('Sios、LuCI 和 SSH 共用此密码。保存后请使用新密码重新登录。'),
    save,status);
  form.addEventListener('submit',event=>{
    event.preventDefault();
    if (next.input.value !== repeat.input.value) {
      status.classList.add('error');
      status.textContent = '两次输入的新密码不同。';
      repeat.input.focus();
      return;
    }
    if (!checkNewPassword(next.input,status)) return;
    apply(save,status,async()=>{
      const args = {action:'password',current:blank?'':current.input.value,value:next.input.value};
      for (const secret of [current,next,repeat]) secret.clear();
      let result;
      try {
        result = await call('admin_change',args);
      } catch (error) {
        if (['offline','rpc','unconfirmed'].includes(error.code)) {
          throw new Error('未能确认改密结果。请保留本页，用新密码验证登录。');
        }
        if (error.code === 'incorrect' && !blank && form.isConnected) current.input.focus();
        throw error;
      }
      if (!result?.changed) throw new Error('未能确认改密结果。请保留本页，用新密码验证登录。');
      await logout().catch(()=>{});
      endSession('管理员密码已设置，请使用新密码登录。');
    });
  });
  const page = settingsPage(card('管理员密码',form));
  page.classList.add('account-settings');
  return page;
}
