"""Exercise the real Sios backup page with offline RPC and download fixtures."""
import json
import os
from pathlib import Path
import sys
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright, expect

web = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parents[1]/'web'


def serve(route):
    name = urlsplit(route.request.url).path.lstrip('/')
    if not name:
        route.fulfill(content_type='text/html', body='<!doctype html><body></body>')
    elif '/' not in name and name.endswith('.js'):
        route.fulfill(content_type='text/javascript', path=web/name)
    else:
        route.abort()


with sync_playwright() as pw:
    browser = pw.chromium.launch(channel=os.getenv('CHROME_CHANNEL'))
    for width in (390, 1440):
        page = browser.new_page(viewport={'width': width, 'height': 900})
        page.set_default_timeout(4000)
        errors = []
        page.on('pageerror', lambda err: errors.append(str(err)))
        page.route('http://fixture.test/**', serve)
        page.goto('http://fixture.test/')
        page.evaluate("""async()=>{
          const {backupPage}=await import('/maintenance.js');
          const title='定时锁频与锁小区';
          const fixture={format:'sios-settings',schema:1,board:'lab',settings:{
            timezone:'UTC',lock_schedule:{['a'.repeat(64)]:[
              {enabled:true,time:'22:00',days:'67',operation:{mode:'band',target:'band',rat:'NR',entries:[{band:78}]}},
              {enabled:false,time:'07:00',days:'17',operation:{mode:'automatic'}}
            ]}}};
          window.calls=[];
          document.body.append(backupPage({supported:true,allowed:true,can_restore:true,board:'lab',
            sections:[title],max_bytes:112*1024,inline_bytes:12288,chunk_bytes:8192},{
            call:async(method,input)=>{
              if(method==='settings_backup_export')return {file:JSON.stringify(fixture),sections:[title]};
              if(method==='settings_backup_inspect'){
                const has=!!JSON.parse(input.file).settings.lock_schedule;
                return {revision:'abc',summary:has?[title]:['时区'],lock_schedule:has};
              }
              throw Error(method);
            },apply:(_b,_n,f)=>f(),outlet:()=>document.createElement('p'),
            confirm:(_t,msg)=>{window.warning=msg;return true;},
            configure:async(kind,args,rev)=>{calls.push({kind,args,rev});return true;},setTheme:()=>{}
          }))
        }""")
        with page.expect_download() as download:
            page.get_by_role('button', name='下载备份', exact=True).click()
        data = json.loads(download.value.path().read_text(encoding='utf8'))
        assert len(data['settings']['lock_schedule']['a'*64]) == 2
        for idx in range(2):
            if idx:
                del data['settings']['lock_schedule']
            page.locator('input[type=file]').set_input_files({
                'name': 'fixture.json', 'mimeType': 'application/json',
                'buffer': json.dumps(data).encode()})
            button = page.get_by_role('button', name='应用', exact=True)
            expect(button).to_be_enabled()
            assert page.get_by_text('将覆盖对应模组', exact=False).is_visible() == (idx == 0)
            assert len(page.evaluate('calls')) == idx
            button.click()
            page.wait_for_function(f'calls.length === {idx+1}')
            call = page.evaluate('calls.at(-1)')
            assert call['kind'] == 'settings_restore' and call['rev'] == 'abc'
            assert json.loads(call['args']['file'])['settings'] == data['settings']
            assert ('设备本地时间' in page.evaluate('warning')) == (idx == 0)
        assert not errors, errors
        page.close()
    browser.close()
print('PASS desktop/mobile settings download, preview, confirm, restore and legacy omission')
