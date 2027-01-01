"""Use only with a fresh local check-adapter-lab.py --serve fixture."""
import os
import re
import sys
from playwright.sync_api import sync_playwright

if len(sys.argv)!=2 or not re.fullmatch(r"http://127\.0\.0\.1:[0-9]+/",sys.argv[1]):
    sys.exit("Pass the loopback URL printed by check-adapter-lab.py --serve")
root=sys.argv[1]
with sync_playwright() as p:
    browser=p.chromium.launch(channel=os.getenv("SIOS_BROWSER"))
    for width in (390,1440):
        page=browser.new_page(viewport=dict(width=width,height=900), reduced_motion="reduce")
        page.route("**/*",lambda r:r.continue_() if r.request.url.startswith(root) else r.abort())
        page.set_default_timeout(6000)
        errors=[]
        page.on("pageerror",lambda e:errors.append(str(e)))
        def click(label):
            page.get_by_role("button",name=label,exact=True).first.click()
        try:
            page.goto(root+"#overview")
            click("登录")
            usage=page.locator(".traffic-body").inner_text()
            assert "977 KB/s" in usage and "244 KB/s" in usage and usage.count("4.8 MB")==2,usage
            page.goto(root+"#internet/cellular/locks")
            plan=page.locator(".lock-plan")
            for action,expected in [("band-NR","n78"),("cell-NR","PCI 0")]:
                click("添加定时")
                if action=="cell-NR":
                    plan.locator(".choice-trigger").first.click()
                    page.get_by_role("option",name="5G 锁小区",exact=True).click()
                if action=="band-NR":
                    plan.locator(".lock-band-grid input").first.check()
                else:
                    plan.locator("input[name=pci]").fill("0")
                    plan.locator("input[name=arfcn]").fill("640000")
                click("保存定时设置")
                click("确认保存")
                plan.get_by_text("删除",exact=True).wait_for()
                page.reload()
                plan.get_by_text("删除",exact=True).wait_for()
                assert expected in plan.inner_text()
                click("删除")
                click("确认保存")
                plan.get_by_text("删除",exact=True).wait_for(state="detached")
            assert not errors,errors
            print("PASS staged UI and RPC",width)
        except Exception:
            print(errors,page.locator("body").inner_text()[-500:])
            raise
        finally:
            page.close()
