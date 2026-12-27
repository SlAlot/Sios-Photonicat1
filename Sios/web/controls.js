import {el,icon} from './ui.js';
import {surfaceMotion,reducedMotion} from './motion.js';
import {sheetDrag} from './picker-sheet.js';
import {searchInput} from './search-input.js';

// Keep a native form control as the source of truth. Drafts, FormData, validity,
// and programmatic updates all continue to use the same value and disabled state.
let activePicker=null,sequence=0;
const optionRefresh=new WeakMap();
const unavailable=o=>o.disabled||o.parentElement?.matches('optgroup:disabled');
const preventNativePicker=event=>event.preventDefault();
export function closePicker(){activePicker?.(true);}
function enhance(select) {
  if(select.dataset.enhanced || select.multiple || !select.parentNode)return;
  select.dataset.enhanced='true';
  const label=select.getAttribute('aria-label') || select.labels?.[0]?.querySelector('span')?.textContent || '选项';
  const binary=select.options.length===2 && [...select.options].every(o=>['true','false'].includes(o.value));
  const segmented=select.dataset.presentation==='segments';
  const wrapper=el('span',{class:'choice-control'+(binary?' choice-switch':segmented?' choice-segments':'')});
  select.before(wrapper);wrapper.append(select);
  select.hidden = true;
  select.inert = true;
  // Older labels can still forward activation to a hidden native select.
  select.addEventListener('click', preventNativePicker);
  const trigger=el('button',{type:'button',class:binary?'switch-control':'choice-trigger',
    'aria-label':binary||label.startsWith('选择')?label:'选择'+label,role:binary?'switch':null},
    binary?el('span',{class:'switch-track','aria-hidden':'true'},el('span')):el('span',{class:'choice-value'}),
    binary?null:icon('chevron-right'));
  if(!binary){trigger.setAttribute('aria-haspopup','dialog');trigger.setAttribute('aria-expanded','false');
    const value=trigger.querySelector('.choice-value');value.id='choice-value-'+(++sequence);
    if(!select.dataset.triggerLabel)trigger.setAttribute('aria-describedby',value.id);}
  const segments=segmented?el('span',{class:'segments',role:'group','aria-label':label},
    [...select.options].map(option=>el('button',{type:'button',onclick:()=>commit(option.value)},option.label))):null;
  wrapper.append(segments||trigger);
  let syncOpen=null;
  function sync(){
    trigger.disabled=select.disabled||(binary&&![...select.options].some(o=>o.value!==select.value&&!unavailable(o)));
    if(binary)trigger.setAttribute('aria-checked',String(select.value==='true'));
    else trigger.querySelector('.choice-value').textContent=select.dataset.triggerLabel || select.selectedOptions[0]?.label || '请选择';
    if(segments)[...segments.children].forEach((button,i)=>{
      button.disabled=select.disabled||!select.options[i]||unavailable(select.options[i]);
      button.setAttribute('aria-pressed',String(!!select.options[i]?.selected));
    });
    syncOpen?.();
  }
  function commit(value){
    if(select.disabled||![...select.options].some(option=>option.value===value&&!unavailable(option)))return;
    if(select.value===value)return;
    select.value=value;
    trigger.removeAttribute('aria-invalid');
    select.dispatchEvent(new Event('input',{bubbles:true}));
    select.dispatchEvent(new Event('change',{bubbles:true}));sync();
  }
  for(const key of ['value','disabled','selectedIndex']){
    const descriptor=Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype,key);
    Object.defineProperty(select,key,{configurable:true,get(){return descriptor.get.call(this);},
      set(value){descriptor.set.call(this,value);sync();}});
  }
  select.addEventListener('change',sync);select.addEventListener('input',sync);
  const invalid=event=>{event.preventDefault();trigger.focus();trigger.setAttribute('aria-invalid','true');};
  select.addEventListener('invalid',invalid);
  trigger.addEventListener('click',event=>{event.preventDefault();if(binary)commit(select.value==='true'?'false':'true');else open(event.detail>0);});
  trigger.addEventListener('keydown',event=>{if(!binary&&['ArrowDown','ArrowUp'].includes(event.key)){event.preventDefault();open(false);}});
  function open(pointer){
    if(select.disabled)return;
    closePicker();
    const id='choice-'+(++sequence);
    const dialog=el('dialog',{id:id+'-dialog',class:'choice-dialog','aria-labelledby':id,
      'data-picker-kind':select.dataset.pickerKind});
    const alignEnd=select.dataset.pickerAlign==='end';
    const visibleCount=[...select.options].filter(o=>!o.hidden).length;
    dialog.toggleAttribute('data-short',visibleCount>0&&visibleCount<=7&&[...select.options].some(o=>!o.hidden&&!unavailable(o)));
    dialog.toggleAttribute('data-pointer',pointer);
    dialog.addEventListener('keydown',()=>dialog.removeAttribute('data-pointer'),{capture:true});
    dialog.addEventListener('pointerdown',()=>dialog.setAttribute('data-pointer',''));
    dialog.addEventListener('pointermove',event=>{if(event.pointerType==='mouse'&&!dialog.hasAttribute('data-pointer'))dialog.setAttribute('data-pointer','');});
    const list=el('div',{class:'choice-options',role:'listbox','aria-label':label});
    let closing=false,disposed=false,prefix='',lastType=0;
    const narrow=matchMedia('(max-width:767px)');
    const animate=surfaceMotion(dialog,()=>narrow.matches?'sheet':'popover');
    let choiceFocus=null;
    const dispose=()=>{
      if(disposed)return;
      disposed=true;
      detachDrag();animate.cancel();dialog.close();dialog.remove();
      trigger.setAttribute('aria-expanded','false');trigger.removeAttribute('aria-controls');
      if(activePicker===close)activePicker=null;
      if(trigger.isConnected)(choiceFocus?.isConnected ? choiceFocus : trigger).focus({preventScroll:true});
    };
    const visual=window.visualViewport;
    let viewportFrame=0,placement=null;
    function fitViewport(){
      viewportFrame=0;
      const height=visual?.height??innerHeight;
      const viewportTop=visual?.offsetTop??0;
      const bottom=Math.max(0,innerHeight-height-viewportTop);
      dialog.style.setProperty('--picker-available',height+'px');
      dialog.style.setProperty('--picker-obscured',bottom+'px');
      if(!dialog.open||narrow.matches){placement=null;return;}
      const viewportLeft=visual?.offsetLeft??0,viewportWidth=visual?.width??innerWidth;
      const anchor=trigger.getBoundingClientRect();
      const minWidth=visibleCount>7 ? (alignEnd?340:300) : 224;
      const width=Math.min(Math.max(minWidth,anchor.width),360,viewportWidth-24);
      const start=alignEnd?anchor.right-width:anchor.left;
      const left=Math.max(viewportLeft+12,Math.min(start,viewportLeft+viewportWidth-width-12));
      dialog.style.setProperty('--picker-width',width+'px');
      dialog.style.setProperty('--picker-left',left+'px');
      const menuHeight=dialog.offsetHeight;
      const floor=viewportTop+12,ceiling=viewportTop+height-menuHeight-12;
      const below=anchor.bottom+6,above=anchor.top-menuHeight-6;
      if(placement!=='above'||above<floor)placement=below<=ceiling?'below':'above';
      const top=Math.max(floor,Math.min(placement==='above'?above:below,ceiling));
      dialog.style.setProperty('--picker-top',top+'px');
    }
    function queueFit(){if(!closing&&!viewportFrame)viewportFrame=requestAnimationFrame(fitViewport);}
    const sizeChanges=new ResizeObserver(queueFit);
    const close=(immediate=false)=>{
      if(closing&&!immediate)return;
      closing=true;dialog.inert=true;
      syncOpen=null;selectionObserver?.disconnect();
      removeEventListener('resize',queueFit);
      sizeChanges.disconnect();
      visual?.removeEventListener('resize',queueFit);visual?.removeEventListener('scroll',queueFit);
      cancelAnimationFrame(viewportFrame);
      if(immediate)dispose();else animate(false,dispose);
    };
    activePicker=close;
    const options=[...select.options].map((option,index)=>{
      const detail=option.dataset.description;
      const description=detail?el('small',{id:id+'-detail-'+index},detail):null;
      return el('button',{type:'button',class:'choice-option',role:'option',
        'aria-label':option.label,'aria-describedby':description?.id,'aria-selected':String(option.selected),
        disabled:unavailable(option),hidden:option.hidden,tabindex:option.selected?0:-1,onclick:()=>{
          if(closing)return;
          commit(option.value);
          if(!dialog.isConnected)return;
          if(option.dataset.focusOnSelect)choiceFocus=document.getElementById(option.dataset.focusOnSelect);
          close();
        }},
        el('span',{class:'choice-label'},option.label,description),el('span',{class:'choice-tick','aria-hidden':'true'},'✓'));
    });
    // Preserve the native option groups in the visible picker and in its accessibility tree.
    const groups=new Map();
    [...select.options].forEach((option,index)=>{
      const parent=option.parentElement;
      if(parent.tagName!=='OPTGROUP'){list.append(options[index]);return;}
      if(!groups.has(parent)){
        const heading=el('span',{class:'choice-group-title',id:id+'-group-'+index},parent.label);
        const node=el('div',{class:'choice-group',role:'group','aria-labelledby':heading.id},heading);
        groups.set(parent,{node,items:[]});list.append(node);
      }
      const group=groups.get(parent);group.node.append(options[index]);group.items.push(options[index]);
    });
    let tabTarget=options[select.selectedIndex];
    function tabStop(target){
      if(target===tabTarget)return;
      if(tabTarget)tabTarget.tabIndex=-1;
      if(target)target.tabIndex=0;
      tabTarget=target;
    }
    function move(target){if(target){tabStop(target);target.focus();}}
    list.addEventListener('keydown',event=>{
      if(event.isComposing||event.keyCode===229)return;
      const visible=options.filter(o=>!o.hidden&&!o.disabled),index=visible.indexOf(document.activeElement);
      let target;
      if(event.key==='ArrowDown')target=visible[(index+1)%visible.length];
      else if(event.key==='ArrowUp')target=visible[(index+visible.length-1)%visible.length];
      else if(event.key==='Home')target=visible[0];else if(event.key==='End')target=visible.at(-1);
      else if(event.key.length===1&&!event.ctrlKey&&!event.metaKey&&event.key!==' '){
        prefix=performance.now()-lastType<700?prefix+event.key:event.key;lastType=performance.now();
        target=visible.find(o=>o.textContent.trim().toLocaleLowerCase().startsWith(prefix.toLocaleLowerCase()));
      }else return;
      event.preventDefault();if(target)move(target);
    });
    const noMatch=el('p',{class:'hint choice-empty',role:'status',hidden:visibleCount>0},visibleCount?'没有匹配的选项':'暂无可选项');
    function addSearch(){
      const placeholder=select.dataset.searchPlaceholder;
      const {root,input:search}=searchInput(placeholder || '搜索'+label,placeholder || '搜索选项','清除选项搜索');
      const found=el('span',{class:'choice-found',role:'status',hidden:true});
      // Accept city names typed with spaces as well as the router's Region/City_Name spelling.
      const normalize=value=>value.normalize('NFKC').toLocaleLowerCase().replace(/[_/·]+/g,' ').trim();
      const labels=[...select.options].map(option=>normalize([option.parentElement.tagName==='OPTGROUP'?option.parentElement.label:'',option.label,option.dataset.description].filter(Boolean).join(' ')));
      search.addEventListener('input',()=>{
        const query=normalize(search.value),terms=query.split(/\s+/).filter(Boolean);
        options.forEach((option,i)=>{
          const hide=select.options[i].hidden||!terms.every(term=>labels[i].includes(term));
          if(option.hidden!==hide)option.hidden=hide;
        });
        for(const {node,items} of groups.values())node.hidden=!items.some(option=>!option.hidden);
        const matches=options.filter(o=>!o.hidden),visible=matches.filter(o=>!o.disabled);
        noMatch.hidden=matches.length>0;found.hidden=!query||!matches.length;
        found.textContent=found.hidden?'':'匹配 '+matches.length+' 项';
        tabStop(visible.find(o=>o.getAttribute('aria-selected')==='true')||visible[0]);
        reflectShortcut();
      });
      search.addEventListener('keydown',event=>{
        if(event.isComposing || event.keyCode===229)return;
        const visible=options.filter(o=>!o.hidden&&!o.disabled);
        if(event.key==='ArrowDown'||event.key==='ArrowUp'){
          event.preventDefault();move(event.key==='ArrowDown'?visible[0]:visible.at(-1));
        }else if(event.key==='Enter'&&visible.length===1){event.preventDefault();visible[0].click();}
      });
      dialog.append(el('div',{class:'choice-search-bar',role:'search'},root),found);
      return search;
    }
    let search,selectedIndex=-2,selectedVisible=true;
    const currentLabel=el('span');
    const selectionLink=visibleCount>7?el('button',{type:'button',class:'choice-current',hidden:true,
      title:'定位当前选项',onclick:locateSelection},currentLabel,icon('chevron-right')):null;
    function reflectShortcut(){
      if(!selectionLink)return;
      const selected=options[selectedIndex];
      selectionLink.hidden=!selected||(!selected.hidden&&selectedVisible&&document.activeElement!==selectionLink);
    }
    function locateSelection(){
      const selectedOption=options[select.selectedIndex];if(!selectedOption)return;
      if(search?.value){search.value='';search.dispatchEvent(new Event('input',{bubbles:true}));}
      if(!selectedOption.disabled)move(selectedOption);else search?.focus({preventScroll:true});
      selectedOption.scrollIntoView({block:'nearest',behavior:'instant'});
    }
    const heading=el('div',{class:'choice-heading'},el('div',{class:'choice-caption'},el('h2',{id},label),
      selectionLink),el('button',{class:'choice-done',type:'button',onclick:()=>close()},'取消'));
    const topArea=el('div',{class:'choice-sheet-top'},el('span',{class:'choice-grip','aria-hidden':'true'}),heading);
    const detachDrag=sheetDrag(topArea,dialog,close,reducedMotion);
    dialog.append(topArea);
    if(visibleCount>7)search=addSearch();
    const scroller=el('div',{class:'choice-scroll'},list,noMatch);dialog.append(scroller);
    // Only watch the actual selection while a long menu is open. The shortcut
    // is useful offscreen or under a filter; in view the checkmark is sufficient.
    const selectionObserver=selectionLink?new IntersectionObserver(entries=>{
      if(closing)return;
      for(const entry of entries)if(entry.target===options[selectedIndex])selectedVisible=entry.isIntersecting;
      reflectShortcut();
    },{root:scroller}):null;
    selectionLink?.addEventListener('blur',()=>queueMicrotask(()=>{if(!closing)reflectShortcut();}));
    syncOpen=()=>{
      if(select.disabled){close(true);return;}
      const index=select.selectedIndex;if(index===selectedIndex)return;
      const old=options[selectedIndex],next=options[index];
      if(old){old.setAttribute('aria-selected','false');selectionObserver?.unobserve(old);}
      selectedIndex=index;selectedVisible=true;
      if(next){
        next.setAttribute('aria-selected','true');selectionObserver?.observe(next);
        if(selectionLink){const value=select.options[index].label;currentLabel.textContent='当前选项 · '+value;selectionLink.setAttribute('aria-label','定位当前选项 · '+value);}
      }
      reflectShortcut();
    };
    dialog.addEventListener('cancel',event=>{event.preventDefault();close();});
    dialog.addEventListener('click',event=>{if(event.target===dialog){const r=dialog.getBoundingClientRect();if(event.clientX<r.left||event.clientX>r.right||event.clientY<r.top||event.clientY>r.bottom)close();}});
    document.body.append(dialog);
    dialog.showModal();syncOpen();fitViewport();sizeChanges.observe(dialog);
    trigger.setAttribute('aria-expanded','true');trigger.setAttribute('aria-controls',dialog.id);
    animate(true);const first=options.find(o=>o.getAttribute('aria-selected')==='true'&&!o.hidden&&!o.disabled)||options.find(o=>!o.hidden&&!o.disabled);
    if(first)move(first);else dialog.querySelector('.choice-done').focus({preventScroll:true});
    addEventListener('resize',queueFit);
    visual?.addEventListener('resize',queueFit);visual?.addEventListener('scroll',queueFit);
  }
  optionRefresh.set(select,()=>{
    if(trigger.getAttribute('aria-expanded')==='true')closePicker();
    const isBinary=select.options.length===2&&[...select.options].every(o=>['true','false'].includes(o.value));
    if(!segments&&binary===isBinary){sync();return;}
    const focused=wrapper.contains(document.activeElement);
    select.removeEventListener('input',sync);select.removeEventListener('change',sync);select.removeEventListener('invalid',invalid);
    for(const key of ['value','disabled','selectedIndex'])delete select[key];
    delete select.dataset.enhanced;wrapper.replaceWith(select);enhance(select);
    if(focused)select.parentElement.querySelector('button:not(:disabled)')?.focus({preventScroll:true});
  });
  sync();
}

export function enhanceControls(root=document){
  root.querySelectorAll('select:not([data-enhanced])').forEach(enhance);
  root.querySelectorAll('input[type="checkbox"]').forEach(input=>{
    input.closest('label')?.classList.add('check-label');
  });
}
// Enhances only newly inserted content. No per-control observer or idle loop.
const observer=new MutationObserver(records=>{
  const changed=new Set();
  for(const record of records){
    const target=record.target.nodeType===1?record.target:record.target.parentElement;
    const select=target?.closest('select');if(select&&optionRefresh.has(select))changed.add(select);
    for(const node of record.addedNodes)if(node.nodeType===1){
      if(node.matches('select'))enhance(node);else enhanceControls(node);
    }
  }
  for(const select of changed)if(select.isConnected)optionRefresh.get(select)();
});
observer.observe(document.getElementById('app'),{childList:true,characterData:true,attributes:true,attributeFilter:['disabled','label','selected','value'],subtree:true});
addEventListener('hashchange',()=>closePicker());
document.addEventListener('visibilitychange',()=>{if(document.hidden)activePicker?.(true);});
