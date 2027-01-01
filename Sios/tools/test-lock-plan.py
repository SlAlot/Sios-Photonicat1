"""Exercise the real schedule editor with offline radio and RPC fixtures."""
import os, sys
from pathlib import Path
from playwright.sync_api import sync_playwright

web = Path(sys.argv[1]) if len(sys.argv)>1 else Path(__file__).resolve().parents[1]/'web'
app = (web/'app.js').read_text(encoding='utf-8')
panel = (web/'panel.js').read_text(encoding='utf-8')
ui = (web/'ui.js').read_text(encoding='utf-8')
source = (ui[ui.index('export function el('):].replace('export ', '') +
          app[app.index('function lockSchedule('):app.index('function lockTools(')] +
          app[app.index('const ratNames ='):app.index('function cellLockForm(')] +
          panel[panel.index('export function bandLockOperation'):].split('\n}')[0].replace('export ', '')+'\n}')
with sync_playwright() as w:
    browser = w.chromium.launch(channel=os.getenv('CHROME_CHANNEL'))
    for width in (390, 1440):
        page = browser.new_page(viewport={'width':width, 'height':840})
        page.set_default_timeout(3000)
        page.evaluate("""()=>{""" + source + """
        let on=false, snapshot={lockSchedule:[],groups:{NR:{mode:0,availableBands:[78]}}};
        const supports=()=>true,feature=()=>on,outlet=()=>el('p'),apply=(c,s,fn)=>fn(),
              confirm=()=>true,readLockState=()=>snapshot,
              panelControl=(method,payload)=>{window.saved=payload;snapshot.lockSchedule=payload.rules;};
        const plan=lockSchedule('sim1',{}, {lockBand:true});
        document.body.append(plan.node);
        plan.update(snapshot);
        if(!plan.node.hidden)throw Error('disabled profile exposed');
        on=true;plan.update({});
        if(!plan.node.hidden)throw Error('missing state exposed');
        plan.update(snapshot);
        }""")
        page.get_by_text('添加定时',exact=True).click()
        page.locator('.lock-band-grid input').check()
        page.select_option('[name=repeat]', 'weekend')
        page.select_option('[name=restore]', 'on')
        page.get_by_text('保存定时设置').click()
        page.wait_for_function('window.saved?.rules.length === 2')
        first,second=page.evaluate('saved.rules')
        assert first['days']=='67' and first['operation']['entries']==[{'band':78}]
        assert second['days']=='17' and second['operation']=={'mode':'automatic'}
        page.get_by_text('删除',exact=True).first.click()
        page.wait_for_function('window.saved.rules.length === 1')
        page.close()
        print('PASS schedule gating, Sunday rollover and deletion',width)
    browser.close()
