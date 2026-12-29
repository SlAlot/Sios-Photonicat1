"""Verify USB mode changes through the real UI and a loopback transaction stub."""
from threading import Thread
import os
from playwright.sync_api import sync_playwright
from demo import server
import demo
from pathlib import Path
if os.environ.get('SWRT_WEB'):
    demo.WEB=Path(os.environ['SWRT_WEB']).resolve()

with sync_playwright() as pw:
    browser=pw.chromium.launch(channel=os.getenv('SIOS_BROWSER'))
    for width in (390,1440):
        with server(readonly=False) as srv:
            d=srv.device.data
            d['capabilities'].update(features=['swrt','usb'],kinds=['usb_tether'],
                methods=['capabilities','overview','hardware_status','usb_tether','config_status','config_submit','logout'])
            d['hardware_status']=dict(ok=True,usb=dict(mode='storage',revision='start'),devices=[])
            link=d['usb_tether']=dict(revision='first',configured=False,devices=[dict(id='st12345678',protocol='ncm')])
            submit=srv.device.submit
            def apply(owner,args):
                response=submit(owner,args)
                link.update(configured=link['enabled'],link=link['enabled'])
                return response
            srv.device.submit=apply
            Thread(target=srv.serve_forever,daemon=True).start()
            try:
                page=browser.new_page(viewport={'width':width,'height':844},reduced_motion='reduce')
                page.set_default_timeout(5500)
                page.goto('http://'+srv.host+'/#system/usb')
                page.get_by_role('button',name='登录',exact=True).click()
                def choose(title,label):
                    page.get_by_role('button',name='选择'+title).click()
                    page.locator('dialog').get_by_text(label,exact=True).click()
                save=page.get_by_role('button',name='保存',exact=True)
                choose('工作模式','USB 上联')
                choose('线路策略','优先使用 USB')
                choose('上联协议','CDC-NCM')
                save.click()
                page.get_by_text('USB 上联已连接。',exact=True).wait_for()
                assert srv.device.settings['usb_tether']==dict(enabled=True,policy='direct',protocol='ncm')
                page.reload()
                page.get_by_text('USB 上联已连接。',exact=True).wait_for()
                assert page.locator('[name=usb_uplink_protocol]').input_value()=='ncm'
                choose('工作模式','USB 主机（存储与外设）')
                save.click()
                page.get_by_text('USB 主机已就绪，可接入 U 盘、硬盘等外设。',exact=True).wait_for()
                assert srv.device.settings['usb_tether']==dict(enabled=False)
                print('PASS',width,'USB submit, reload, disable')
                page.close()
            finally:
                srv.shutdown()
