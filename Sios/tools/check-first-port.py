"""Replay synthetic native replies saved by tools/first-port/run.py on loopback."""
import argparse
import json
import os
from pathlib import Path
from threading import Thread

from playwright.sync_api import sync_playwright
import demo

cli = argparse.ArgumentParser(description=__doc__)
cli.add_argument('work', type=Path, help='Directory with image/www-sios and fixture.json')
args = cli.parse_args()
if not __debug__:
    cli.error('Enable Python assertions')
demo.WEB = (args.work/'image/www-sios').resolve()
assert not list(demo.WEB.rglob('photonicat*'))
data = json.loads((args.work/'fixture.json').read_text())
assert data['capabilities']['features'] == ['battery']
assert 'hardware_save' not in data['capabilities']['methods']
with sync_playwright() as pw:
    browser = pw.chromium.launch(channel=os.getenv('SIOS_BROWSER'))
    for width in (390, 1440):
        with demo.server(readonly=True) as srv:
            srv.device.data.update(data)
            base = 'http://'+srv.host+'/'
            page = browser.new_page(viewport={'width':width,'height':844})
            errors = []
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.on('response', lambda res: errors.append(res.url) if res.status==404 else None)
            page.route('**/*', lambda r: r.continue_() if r.request.url.startswith(base) else r.abort())
            page.set_default_timeout(6000)
            Thread(target=srv.serve_forever, daemon=True).start()
            try:
                page.goto(base+'#overview')
                page.get_by_role('button',name='登录',exact=True).click()
                page.locator('.pcat-cell').wait_for()
                assert page.locator('.pcat-cell').inner_text()=='74'
                page.locator('.pcat-cell').click()
                page.get_by_text('剩余电量',exact=True).wait_for()
                assert page.url.endswith('#system/battery')
                assert not page.get_by_text('保存电源策略').count()
                page.reload()
                page.get_by_text('剩余电量',exact=True).wait_for()
                assert not errors, errors
                print('PASS isolated portable UI',width)
            finally:
                page.close()
                srv.shutdown()
    browser.close()
