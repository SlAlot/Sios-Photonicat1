"""Serve two firmware revisions from one loopback origin and preserve the browser cache."""
from pathlib import Path
from threading import Thread
from playwright.sync_api import sync_playwright
import demo, os, re, sys

demo.WEB = Path(sys.argv[1]).resolve()
html = (demo.WEB/'index.html').read_text(encoding='utf-8')
folder = re.search(r'src="./(modules-[0-9a-f]+)/app.js', html)[1]
hardware = (demo.WEB/'hardware.js').read_text(encoding='utf-8')
old = hardware.replace('export function diskKeepaliveCard', 'function diskKeepaliveCard')
assert old != hardware

class Upgrade(demo.Handler):
    def do_GET(self):
        if self.path == '/index.html' and self.server.legacy:
            return self.reply(200, html.replace(folder+'/', '').encode(), 'text/html; charset=utf-8')
        if self.path == '/portable.js' and self.server.legacy:
            # The old release imported the board module before authentication.
            body = b"import './photonicat.js';\n" + (demo.WEB/'portable.js').read_bytes()
            return self.reply(200, body, 'text/javascript')
        if self.path == '/hardware.js':
            self.server.legacy_hits += 1
            body = (old if self.server.legacy else hardware).encode()
            self.send_response(200)
            self.send_header('Cache-Control', 'public, max-age=3600')
            self.send_header('Content-Type', 'text/javascript')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        super().do_GET()

with demo.server() as srv, sync_playwright() as p:
    srv.device.data['capabilities']['features'].append('swrt')
    srv.RequestHandlerClass = Upgrade
    srv.legacy = True
    srv.legacy_hits = 0
    Thread(target=srv.serve_forever, daemon=True).start()
    base = 'http://'+srv.host+'/'
    with p.chromium.launch(channel=os.environ.get('SIOS_BROWSER')) as browser:
        page = browser.new_page()
        page.set_default_timeout(12000)
        errors, seen = [], []
        page.on('pageerror', lambda e: errors.append(str(e)))
        page.on('request', lambda req: seen.append(req.url))
        page.goto(base+'index.html')
        assert any('diskKeepaliveCard' in e for e in errors), errors
        assert page.locator('.sios-startup').is_visible()
        assert page.locator('.sios-startup .brand-logo img:visible').evaluate('el => el.naturalWidth > 0')
        retry = page.locator('.sios-startup-help a')
        assert not retry.is_visible()
        retry.wait_for(state='visible', timeout=7500)
        page.emulate_media(reduced_motion='reduce')
        assert retry.is_visible()
        assert page.locator('.sios-wave i').first.evaluate("el => getComputedStyle(el).animationName === 'none'")
        page.emulate_media(reduced_motion='no-preference')
        assert srv.legacy_hits == 1
        srv.legacy = False
        errors.clear()
        page.reload()
        page.get_by_role('button', name='登录', exact=True).click()
        page.locator('.header-tools').wait_for()
        page.wait_for_load_state('networkidle')
        c = page.context.new_cdp_session(page)
        c.send('Network.enable')
        for hard in (False, True, True):
            seen.clear()
            c.send('Network.setCacheDisabled', {'cacheDisabled': hard})
            page.reload()
            page.locator('.header-tools').wait_for()
            page.wait_for_load_state('networkidle')
            assert base+folder+'/hardware.js' in seen
            assert base+folder+'/photonicat.js' in seen
            assert srv.legacy_hits == 1 and not errors, errors
        print('PASS stale hardware.js reproduced, fallback, login, normal and two cache-disabled reloads', folder)
    srv.shutdown()
