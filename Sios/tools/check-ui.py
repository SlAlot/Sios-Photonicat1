"""Exercise staged-style navigation against a loopback-only demo in Edge or Chromium."""
from contextlib import ExitStack
from demo import WEB, server
from playwright.sync_api import sync_playwright
from threading import Thread
import os
import re

paths=['overview','internet','wifi','devices','system']+re.findall(
    r"'([a-z0-9_-]+/[a-z0-9_/-]+)': \[",(WEB/'navigation.js').read_text('utf-8'))


def run(browser,width,height,readonly):
    with server(readonly=readonly) as srv, ExitStack() as cleanup:
        Thread(target=srv.serve_forever,daemon=True).start()
        cleanup.callback(srv.shutdown)
        dev=srv.device
        root='http://'+srv.host+'/'
        errors=[]
        page=browser.new_page(viewport={'width':width,'height':height},reduced_motion='reduce')
        page.set_default_timeout(4500)
        page.on('pageerror',lambda exc:errors.append(str(exc)))
        page.on("console",lambda m:print(m.text[:160],flush=True) if m.type=="error" else None)
        page.route('**/*',lambda r:r.continue_() if r.request.url.startswith(root) else r.abort())
        def visit(path):
            page.goto(root+'#'+path)
            page.wait_for_timeout(300)
            text=page.locator('body').inner_text()
            expected=path
            if path in ('system/battery','system/photonicat'):
                # The stock demo advertises neither hardware feature.
                assert not {'battery','photonicat'}.intersection(dev.data['capabilities']['features'])
                assert not page.locator(f'a[href="#{path}"]:visible').count()
                page.locator('.overview-summary').wait_for()
                expected='overview'
            if expected!=page.url.split('#')[-1] or re.search(r'Cannot read|undefined|is not a function|is not defined',text):
                errors.append((path,page.url,text[-100:]))
        def click(label):
            page.get_by_role('button',name=label,exact=True).first.click()
        # No inline step: test the dedicated setup_status call on first login.
        dev.data['overview'].pop('setup_step')
        page.goto(root+'#overview')
        click('登录')
        page.locator('.overview-summary').wait_for()
        assert 'setup_status' in dev.calls
        if readonly:
            visit('internet/ddns')
            assert not page.locator('form.settings-form button:enabled:visible').count()
            visit('system/reboot')
            assert not page.get_by_role('switch',name='定时重启').count()
            visit('internet/diagnostics')
            assert page.get_by_role('button',name='开始检测').is_disabled()
        else:
            for path in ([] if os.getenv('SIOS_FOCUSED') else paths):
                visit(path)
            print(width,'routes',0 if os.getenv('SIOS_FOCUSED') else len(paths),'issues',errors,flush=True)
            visit('internet/cellular/signaling')
            page.get_by_text('Demo event 1',exact=False).first.wait_for()
            click('下一页')
            page.get_by_text(re.compile('Demo event 51$')).first.wait_for()
            with page.expect_download():
                click('导出历史记录')
            endpoint=root+'cgi-bin/sios-signaling-export?type=history&generation=1'
            assert page.request.get(endpoint).status==403
            headers={'Authorization':'Bearer '+next(iter(dev.sessions))}
            assert page.request.get(endpoint,headers=headers).status==200
            stranger=dev.rpc({'id':1,'params':['','session','login',{}]})['result'][1]['ubus_rpc_session']
            assert page.request.get(endpoint,headers={'Authorization':'Bearer '+stranger}).status==403
            dev.data['signaling_status']['generation']='2'
            assert page.request.get(endpoint,headers=headers).status==410
            click('下一页')
            page.get_by_text('记录已更新，请刷新后重试。').first.wait_for()
            click('刷新状态')
            page.get_by_text(re.compile('Demo event 1$')).first.wait_for()
            visit('system/reboot')
            page.get_by_role('switch',name='定时重启').click()
            click('保存定时设置')
            page.wait_for_timeout(240)
            assert dev.data['reboot_schedule']['enabled']
            visit('internet/diagnostics')
            click('开始检测')
            page.get_by_text('网络连接正常',exact=True).wait_for()
            assert dev.calls.count('diagnostic_run')==6
            visit('internet/ddns')
            page.locator('input[name=label]').fill('sample')
            page.locator('input[name=token]').fill('0'*36)
            click('应用')
            page.wait_for_timeout(450)
            assert dev.settings.get('ddns',{}).get('label')=='sample'
            page.reload()
            page.locator('input[name=label]').wait_for()
            assert page.locator('input[name=label]').input_value()=='sample'
            assert dev.calls.count('config_submit')==1 and dev.calls.count('config_status')>=2
            for method,field,path in [('ddns','interfaces','internet/ddns'),('system_log','limit','system/logs'),
                                      ('reboot_schedule','days','system/reboot'),('ipv6','wan','internet/ipv6')]:
                dev.data[method].pop(field)
                visit(path)
        if not readonly and width==1440:
            for step in [1,2,3,4]:
                dev.data['setup_status']['step']=step
                page.reload()
                page.wait_for_url(re.compile(r'system/guide[?]setup=1'))
                page.locator(f'[data-step="{step}"] #guide-step-title').wait_for()
                page.wait_for_timeout(300)
                assert page.locator('.overview-summary').count()==0
                assert not re.search('undefined|Cannot read',page.locator('body').inner_text())
            dev.data['setup_status']['step']=9
            page.reload()
            page.get_by_text('暂时无法核对首次设置进度。').first.wait_for()
        assert not errors,errors
        page.close()
        print('PASS',width,'readonly',readonly,flush=True)


with sync_playwright() as p:
    browser=p.chromium.launch(channel=os.getenv('SIOS_BROWSER'))
    for size in [(1440,1000),(390,844)]:
        for readonly in (True,False):
            run(browser,*size,readonly)
    browser.close()
