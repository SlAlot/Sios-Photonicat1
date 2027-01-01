from pathlib import Path
from playwright.sync_api import sync_playwright
import sys, os
web=Path(sys.argv[1]) if len(sys.argv)>1 else Path(__file__).resolve().parents[1]/'web'
with sync_playwright() as w:
 b=w.chromium.launch(channel=os.getenv('CHROME_CHANNEL'))
 p=b.new_page(viewport=dict(width=1440,height=850))
 p.set_default_timeout(5000)
 errors=[]
 p.on('pageerror',lambda err: errors.append(str(err)))
 def local(r):
  url=r.request.url.split('?')[0]
  f=web/url.split('https://sios.test/')[-1]
  if not url.startswith('https://sios.test/') or '..' in url or not f.is_file() or f.name=='app.js':return r.abort()
  r.fulfill(path=f)
 p.route('**/*',local)
 p.goto('https://sios.test/index.html')
 ev=p.evaluate
 ev("""async()=>{
 if(document.querySelector('meta[name="sios-profile"]')?.content!=='air6-openwrt'){
   const {setFeatures}=await import('/features.js');
   setFeatures({api:1,methods:['overview','sms_list','sms_send','sms_forward_settings'],features:['integrated']});
 }
 const {smsPage}=await import('/sms.js');
 window.sends=[];window.ok=false;window.bad=true;window.messages=[];
 const call=async(m,a)=>{
 if(m==='sms_list')return {loaded:true,messages};
 if(m==='sms_send'){sends.push(a);if(bad)throw Error('测试失败');messages.push({...a,id:2,direction:'outgoing',phone:a.recipient});return {id:2}}
 if(m==='sms_forward_settings')return {enabled:true,tokenSet:true,runtime:{accepted:3}};
 throw Error(m)};
 document.body.innerHTML='<div class="layout"><main id="main"><h1>短信</h1></main></div>';
 window.ws=smsPage('air6','air6',{smsSend:true},{},{call,notify:()=>{},outlet:()=>document.createElement('div'),draftsByModem:new Map(),confirm:async()=>ok,apply:async(b,s,fn)=>{try{await fn()}catch(e){s.textContent=e.message}}});
 document.querySelector('main').append(ws);ws.mount()
 }""")
 click=p.click
 op='[aria-label="写短信"]'
 dialog='dialog.sms-editor[open]'
 click(op);p.wait_for_selector(dialog)
 p.keyboard.press('Escape');p.wait_for_selector(dialog,state='detached')
 ev("messages.push({id:1,phone:'10086',content:'您好，已收到您的查询。',direction:'incoming',timestampMs:Date.now()});ws.refreshCurrent()")
 p.wait_for_selector('.sms-row-phone')
 click(op);p.wait_for_timeout(330)
 print(ev("""()=>['dialog','input[type=tel]','textarea','.sms-compose-footer'].map(s=>{let e=document.querySelector(s);return [s,e.offsetWidth,e.offsetHeight,getComputedStyle(e).getPropertyValue('--accent')]})"""))
 assert p.inner_text('.sms-editor header button')=='关闭'
 if len(sys.argv)>2:p.screenshot(path=sys.argv[2])
 p.fill('input[type=tel]','10086');p.fill('textarea','查'*161)
 send='.sms-compose-buttons .btn-primary'
 assert p.is_disabled(send)
 p.fill('textarea','测试')
 p.set_viewport_size(dict(width=390,height=800))
 p.wait_for_selector(dialog,state='detached')
 assert p.input_value('.sms-compose-pane textarea')=='测试'
 p.set_viewport_size(dict(width=1440,height=850));p.wait_for_selector(dialog)
 click(send);assert not ev('sends.length')
 ev('ok=true');click(send);assert p.input_value('textarea')=='测试' and ev('sends.length')==1
 ev('bad=false');click(send);p.wait_for_selector(dialog,state='detached');assert ev('sends.length')==2
 assert p.inner_text('.sms-row-snippet')=='测试'
 click('text=短信转发');p.wait_for_selector('#sms-forward');assert '已提交 3 条' in p.inner_text('#sms-forward')
 p.keyboard.press('Escape');p.emulate_media(reduced_motion='reduce')
 click(op);click('.sms-editor header button');p.wait_for_selector(dialog,state='detached')
 p.set_viewport_size(dict(width=390,height=800));p.click('.sms-message-detail .sms-mobile-back');click(op);assert p.is_visible('.sms-compose-pane textarea') and not p.is_visible(dialog)
 ev('ws.dispose()')
 assert not errors,errors
 print('PASS')
 b.close()
