import {el, button, card, field, formSection, hint, passwordField, select, settingRow, settingsPage, statusList} from './ui.js';

const profileLimit = 8192;
const path = 'internet/wireguard';

function input(name, value, attrs={}) {
  return el('input',{name,value:value??'',required:true,autocomplete:'off',autocapitalize:'off',spellcheck:false,...attrs});
}
function handshook(data) {
  if (data.up===false) return '接口未启动';
  if (data.up!==true || data.handshake==null) return '未知';
  if (data.handshake===0) return '尚无握手记录';
  const date=new Date(data.handshake*1000);
  return Number.isFinite(date.getTime())?date.toLocaleString('zh-CN',{hour12:false}):'未知';
}
function profilePage(data, {apply, configure}) {
  const file = el('input', {type:'file', accept:'.conf,.txt', tabindex:-1, hidden:true, 'aria-label':'WireGuard 配置文件'});
  const filename = el('p', {class:'wg-import-filename', 'aria-live':'polite'}, '尚未选择文件');
  const status = el('p', {class:'form-status', role:'status'});
  const choose = button('选择文件', () => file.click());
  const startup = select('automatic', {'false':'保存为手动启动','true':'随网络启动'}, String(!data.configured || data.automatic === true));
  const submit = button('应用', () => {}, {primary:true, submit:true});
  const validate = () => {
    const selected = file.files[0];
    filename.textContent = selected?.name || '尚未选择文件';
    choose.textContent = selected ? '更换文件' : '选择文件';
    status.textContent = selected && (!selected.size || selected.size > profileLimit) ? '请选择 8 KB 以内的非空配置文件。' : '';
    status.classList.toggle('error', Boolean(status.textContent));
    submit.disabled = !selected || !selected.size || selected.size > profileLimit;
  };
  file.addEventListener('change', validate);
  const editor = el('form', {class:'settings-form', 'data-operation':'network'},
    formSection('配置文件','单对端 IPv4 私网 · .conf · 最多 8 KB',
      file, el('div',{class:'wg-file-row'},filename,choose)),
    formSection('连接',data.configured?'应用后将替换当前隧道的地址、对端和密钥。':null,
      field('随网络启动',startup)),
    el('div', {class:'form-buttons'}, submit), status);
  editor.addEventListener('submit', event => {
    event.preventDefault();
    const selected = file.files[0];
    if (submit.disabled || !selected?.size || selected.size > profileLimit) return;
    const automatic = startup.value === 'true';
    apply(submit,status,async () => {
      startup.disabled = true;
      try {
        const bytes = await selected.arrayBuffer();
        let profile;
        try { profile = new TextDecoder('utf-8', {fatal:true}).decode(bytes); }
        catch { throw new Error('请选择 UTF-8 编码的 WireGuard 配置文件。'); }
        if (!editor.isConnected || editor.closest('[inert]')) return;
        if (await configure('wireguard', {profile, automatic}, data.revision, status)) {
          file.value = '';
          filename.textContent = '已导入';
          if (location.hash.split('?')[0] === '#'+path+'/import') location.hash = path;
        }
      } finally { startup.disabled = false; }
    });
  });
  validate();
  return settingsPage(card(null,editor));
}

export function wireguardPage(data,route,form,refresh,{apply,configure}) {
  if (!data.supported) return settingsPage(card('当前设备暂不可配置',
    hint(data.reason),data.configured?hint('设备上已有此隧道的配置。'):null,
    el('div',{class:'maintenance-actions'},button('重新检测',refresh,{icon:'refresh-cw'}))));
  if (route.base === path+'/standard' || (data.peers && route.base!==path)) return standardEditor(data,{apply,configure});
  const standard=settingRow(data.configured?'标准隧道配置':'建立标准隧道','#'+path+'/standard','network','','服务端与客户端 · 监听端口、多个对端与访问权限');
  if(data.peers){
    const status=el('p',{class:'form-status',role:'status'});
    const remove=button('移除隧道',()=>apply(remove,status,async()=>{
      if(await configure('wireguard',{remove:true},data.revision,status))refresh();
    }),{danger:true});
    return settingsPage(card('本机接口',statusList([
      ['接口',data.up===true?'已启动':data.up===false?'未启动':'未知'],
      ['隧道地址',data.addresses.join('、')],['监听端口',data.listen_port||'动态分配'],
      ['本机公钥',el('code',{class:'wg-public'},data.local_public||'暂时无法读取')],
      ['WAN 入站',data.inbound?(data.automatic?'已允许':'随接口启用'):'关闭']]),
      el('div',{class:'maintenance-actions'},button('刷新状态',refresh,{icon:'refresh-cw'})),standard),
      data.peers.length?data.peers.map((p,i)=>card(p.description||'对端 '+(i+1),statusList([
        ['公钥',el('code',{class:'wg-public'},p.peer_key)],['允许的 IP',p.allowed_ips.join('、')],
        ['端点',p.host?(p.host.includes(':')?'['+p.host+']':p.host)+':'+p.port:'等待对端连接'],
        ['最近握手',handshook({up:data.up,handshake:p.handshake})]]))):card('对端',hint('尚未添加对端。请进入标准隧道配置添加公钥和允许的 IP。')),
      card(null,el('div',{'data-operation':'network'},el('div',{class:'maintenance-actions'},remove),status)));
  }
  if (route.base === path+'/import') return profilePage(data,{apply,configure});
  if (route.base === path+'/setup') {
    const automatic=select('automatic',{'false':'手动','true':'自动'},String(data.automatic===true));
    const psk=input('psk','',{type:'password',autocomplete:'new-password',required:false,maxlength:44,'aria-label':'预共享密钥',placeholder:data.has_psk?'留空保留现有密钥':'按对端要求填写'});
    const editor=form('wireguard',data,[
      formSection('远端服务器','填写对端管理员提供的端点和公钥。',
        field('端点域名或 IPv4 地址',input('host',data.host,{inputmode:'url',maxlength:254,placeholder:'vpn.example.com 或 203.0.113.10'})),
        field('UDP 端口',input('port',data.port||'51820',{type:'number',min:1,max:65535})),
        field('对端公钥',input('peer_key',data.peer_key,{maxlength:44,minlength:44,placeholder:'WireGuard 公钥'})),
        field('预共享密钥',passwordField(psk,'显示或隐藏预共享密钥'))),
      formSection('访问范围','路由器自身发往这个私网的流量使用隧道。',
        field('本机隧道地址',input('address',data.address,{placeholder:'10.7.0.2/32'})),
        field('远端私网网段',input('remote',data.remote,{placeholder:'10.40.0.0/24'}))),
      formSection('随网络启动','首次配置可先手动保存，将本机公钥添加到对端后再开启自动启动。',field('自动启动',automatic))
    ],()=>({automatic:automatic.value==='true'}),'internet/wireguard');
    if (!data.configured) return settingsPage(card(null,editor));
    const status=el('p',{class:'form-status',role:'status'});
    const remove=button('移除隧道',()=>apply(remove,status,async()=>{
      if(await configure('wireguard',{remove:true},data.revision,status))location.hash='internet/wireguard';
    }),{danger:true});
    return settingsPage(card(null,editor),card(null,el('div',{'data-operation':'network'},el('div',{class:'maintenance-actions'},remove),status)));
  }
  const edit=settingRow(data.configured?'编辑隧道':'手动设置','#'+path+'/setup','network','',data.configured?'端点、密钥与访问范围':'输入对端地址和公钥');
  const importRow=settingRow('导入配置文件','#'+path+'/import','download','',data.configured?'从文件替换此隧道':'使用管理员提供的 .conf 文件');
  if (!data.configured) return settingsPage(card('WireGuard 接口',standard),card('快速配置客户端',hint('单对端 IPv4 私网。'),edit,importRow));
  const pub=data.local_public?el('code',{class:'wg-public'},data.local_public):'暂时无法读取';
  return settingsPage(card('隧道状态',statusList([['配置','已保存'],['接口',data.up===true?'已启动':data.up===false?'未启动':'未知'],['最近握手',handshook(data)]]),el('div',{class:'maintenance-actions'},button('刷新状态',refresh,{icon:'refresh-cw'}))),
    card('连接配置',statusList([['远端服务器',data.host+':'+data.port],['远端私网',data.remote],['本机地址',data.address],['本机公钥',pub],
      ...(data.keepalive!=null?[['保活间隔',data.keepalive==='0'?'关闭':data.keepalive+' 秒']]:[])]),standard,edit,importRow));
}

const splitIPs = text => text.trim().split(/[,\s，]+/).filter(Boolean);
function standardEditor(data,{apply,configure}) {
  const toggle=(name,value)=>select(name,{false:'关闭',true:'开启'},String(!!value));
  const secret=(name,placeholder)=>input(name,'',{type:'password',maxlength:44,minlength:44,required:false,autocomplete:'new-password',placeholder});
  const number=(name,value,min=0,max=65535)=>input(name,value,{type:'number',min,max,inputmode:'numeric'});
  const addresses=input('addresses',data.addresses?.join(', ')||data.address,{placeholder:'10.7.0.1/24, fd42:7::1/64'});
  const listen=number('listen_port',data.listen_port??(data.configured?0:51820));
  const mtu=number('mtu',data.mtu??'',1280,9000);
  mtu.required=false;
  mtu.placeholder='自动';
  const privateKey=secret('private_key',data.configured?'留空保留本机密钥':'留空由路由器生成');
  const automatic=select('automatic',{false:'仅保存，停用隧道',true:'启用并随网络启动'},String(data.automatic===true));
  const access={inbound:'允许 WAN 连接监听端口',lan:'允许对端访问局域网',wan:'允许对端通过 WAN 上网',from_lan:'允许局域网访问对端'};
  const switches=Object.entries(access).map(([name,title])=>field(title,toggle(name,data[name])));
  const peers=el('div',{class:'wg-peers'});
  const controls=[];
  const add=button('添加对端',()=>append({},true));
  function update(){
    controls.forEach(({node},i)=>node.querySelector('legend').textContent='对端 '+(i+1));
    add.disabled=controls.length>=16;
  }
  function append(p,focus=false){
    const desc=input('description',p.description,{required:false,maxlength:26,placeholder:'例如，手机'});
    const pub=input('peer_key',p.peer_key,{minlength:44,maxlength:44,placeholder:'对端的 WireGuard 公钥'});
    const psk=secret('psk',p.has_psk?'留空保留该公钥对应的密钥':'可选，双方填写相同的密钥');
    const clear=toggle('clear_psk',false);
    clear.onchange=()=>{psk.disabled=clear.value==='true';if(psk.disabled)psk.value='';};
    const host=input('host',p.host,{required:false,maxlength:254,placeholder:'等待对端连接时留空'});
    const port=number('port',p.port||51820,1);
    const sync=()=>{port.disabled=!host.value.trim();};
    host.oninput=sync;
    sync();
    const allowed=input('allowed_ips',p.allowed_ips?.join(', '),{placeholder:'10.7.0.2/32, fd42:7::2/128'});
    const route=toggle('route',p.route??true);
    const keep=number('keepalive',p.keepalive??0);
    const remove=button('删除对端',()=>{
      controls.splice(controls.indexOf(item),1);
      node.remove();
      update();
    },{danger:true});
    const node=formSection('对端','手机等漫游设备无需填写端点。主动连接时填写域名或 IP 地址，经过 NAT 时可将保活设为 25 秒。',
      field('备注',desc),field('对端公钥',pub),field('预共享密钥',passwordField(psk,'显示或隐藏预共享密钥')),
      p.has_psk?field('清除已保存的预共享密钥',clear):null,
      field('允许的 IP（AllowedIPs）',allowed),field('为允许的 IP 添加路由',route),
      hint('每台远程设备使用独立的 /32 或 /128 地址。默认路由需自行配置，请关闭自动添加路由。'),
      field('端点域名、IPv4 或 IPv6 地址',host),field('端点 UDP 端口',port),field('保活间隔（秒，0 为关闭）',keep),
      el('div',{class:'maintenance-actions'},remove));
    const item={node,read:()=>({description:desc.value.trim(),peer_key:pub.value.trim(),psk:psk.value.trim(),
      clear_psk:clear.value==='true',allowed_ips:splitIPs(allowed.value),route:route.value==='true',
      host:host.value.trim(),port:host.value.trim()?Number(port.value):0,keepalive:Number(keep.value)})};
    controls.push(item);
    peers.append(node);
    update();
    if(focus)desc.focus();
  }
  for(const p of data.peers??(data.configured?[{...data,allowed_ips:[data.remote],route:true}]:[]))append(p);
  const submit=button('应用',()=>{},{primary:true,submit:true});
  const status=el('p',{class:'form-status',role:'status'});
  const editor=el('form',{class:'settings-form','data-operation':'network'},
    formSection('本机接口','作为服务端时设置固定端口，启用 WAN 入站并添加对端。也可以先保存接口，再将本机公钥发给对端。',
      field('本机隧道地址',addresses),hint('支持 IPv4 和 IPv6，多个地址用逗号分隔。'),
      field('监听端口（UDP，0 为随机）',listen),field('本机私钥',passwordField(privateKey,'显示或隐藏本机私钥')),
      field('MTU',mtu),field('启动方式',automatic)),
    formSection('访问权限','仅开放需要的方向。蜂窝网络需有公网可达地址，若上级路由器做了 NAT，还需转发 UDP 端口。',...switches),
    peers,el('div',{class:'maintenance-actions'},add),
    el('div',{class:'form-buttons'},submit),status);
  editor.onsubmit=event=>{
    event.preventDefault();
    const args={addresses:splitIPs(addresses.value),listen_port:Number(listen.value),private_key:privateKey.value.trim(),
      mtu:mtu.value?Number(mtu.value):null,automatic:automatic.value==='true',peers:controls.map(item=>item.read())};
    for(const key of Object.keys(access))args[key]=editor.elements.namedItem(key).value==='true';
    apply(submit,status,async()=>{
      if(await configure('wireguard',args,data.revision,status))location.hash=path;
    });
  };
  return settingsPage(card(null,editor));
}
