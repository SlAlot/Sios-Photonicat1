const gsap=globalThis.gsap;
export const reducedMotion=matchMedia('(prefers-reduced-motion: reduce)');
const running=new Set();
const profiles={
  menu:{y:-5,scale:.99,enter:.145,exit:.10},
  popover:{y:4,scale:.99,enter:.14,exit:.095},
  dialog:{y:7,scale:.995,enter:.17,exit:.115},
  sheet:{y:18,scale:1,enter:.19,exit:.13}
};
gsap?.config({autoSleep:18,nullTargetWarn:false});
function finishRunning(){for(const motion of [...running])motion.finish();}
reducedMotion.addEventListener('change',()=>{if(reducedMotion.matches)finishRunning();});
document.addEventListener('visibilitychange',()=>{if(document.hidden)finishRunning();});

function tween(node,from,to,duration,ease,complete) {
  let done=false;
  const moves = [from,to].some(pose => ['x','y','scale'].some(key => key in pose));
  const clear=()=>gsap.set(node,{clearProps:moves?'transform,opacity,willChange':'opacity,willChange'});
  const finish=()=>{
    if(done)return;
    done=true;running.delete(controller);
    clear();
    complete();
  };
  const timeline=gsap.timeline({paused:true,onComplete:finish});
  const controller={
    cancel(){if(!done){done=true;timeline.kill();running.delete(controller);clear();}},
    finish(){if(!done)timeline.progress(1);}
  };
  node.style.willChange=moves?'transform,opacity':'opacity';
  // Apply the starting state in the same turn as showModal()/open=true; waiting
  // for the next GSAP tick can flash a full-opacity surface in WebKit.
  timeline.fromTo(node,from,{...to,duration,ease,immediateRender:true},0);
  running.add(controller);timeline.play();
  return controller;
}


const pageMotionRuns = new WeakMap();
const compactView = matchMedia('(max-width: 767px)');

export function viewMotion(node, kind = 'page', direction = 0) {
  if (!node) return;
  pageMotionRuns.get(node)?.cancel();
  if (reducedMotion.matches || document.hidden || !node.isConnected) return;
  if (kind === 'compact-page') {
    const from = {opacity:.9, y:direction ? 0 : 3, x:Math.sign(direction)*5};
    const run = tween(node, from, {opacity:1, x:0, y:0, lazy:false}, .19, 'power2.out', () => pageMotionRuns.delete(node));
    pageMotionRuns.set(node, run);
    return;
  }
  const isPage = kind === 'page';
  const offset = direction && compactView.matches ? Math.sign(direction) * 12 : 0;
  const stationary = kind === 'chrome' || kind === 'feedback';
  const from = stationary ? {opacity: 0} : {opacity: isPage ? .38 : 0, x: offset, y: offset ? 0 : isPage ? 5 : 8};
  if (kind === 'login') from.scale = .985;
  const to = stationary ? {opacity: 1, lazy: false} : {opacity: 1, x: 0, y: 0, scale: 1, lazy: false};
  const run = tween(node, from, to,
    isPage ? .24 : .34, 'power2.out', () => pageMotionRuns.delete(node));
  pageMotionRuns.set(node, run);
}

export function stopViewMotion(node) {
  pageMotionRuns.get(node)?.cancel();
  pageMotionRuns.delete(node);
}

// Leave the current surface interactive until its destination is ready.
const exits = new WeakMap();
export function leaveView(node, signal) {
  if (!node?.isConnected || reducedMotion.matches || document.hidden || signal?.aborted) return;
  if (exits.has(node)) return exits.get(node);
  const opacity = Number(gsap.getProperty(node, 'opacity'));
  stopViewMotion(node);
  const login = node.classList.contains('login-wrap');
  const promise = new Promise(resolve => {
    const complete = () => {
      exits.delete(node);
      signal?.removeEventListener('abort', cancel);
      resolve();
    };
    const cancel = () => { motion.cancel(); complete(); };
    const motion = tween(node, {opacity}, {opacity: login ? 0 : .38, lazy: false}, login ? .12 : .09, 'power1.in', complete);
    signal?.addEventListener('abort', cancel, {once:true});
  });
  exits.set(node, promise);
  return promise;
}

export function chartPathMotion(path, next, immediate = false) {
  let previous = path.getAttribute('d');
  gsap.killTweensOf(path, 'attr');
  if (previous === next) return;
  // Unfold a newly sampled endpoint while the history window is filling.
  // The filled area has two extra baseline vertices after its last sample.
  const shape = d => (d.match(/[MLZ]/g) || []).join('');
  if (/^ML*Z?$/.test(shape(previous)) && shape(next) === shape(previous).replace(/Z?$/, 'L$&')) {
    const tail = previous.match(path.classList.contains('traffic-live-area') ? /( L[^LZ]+ L[^LZ]+ Z)$/ : /$/);
    const line = tail ? previous.slice(0, tail.index) : '';
    const endpoint = line.match(/[ML]([^MLZ]+)$/);
    if (endpoint) previous = line + ' L' + endpoint[1] + tail[0];
  }
  // Only interpolate compatible paths. Missing samples must keep real gaps.
  const compatible = previous && next && previous.match(/[MLZ]/g)?.join('') === next.match(/[MLZ]/g)?.join('');
  if (immediate || !compatible || !path.isConnected || document.hidden || reducedMotion.matches) {
    path.setAttribute('d', next);
    return;
  }
  let controller;
  const finish = () => {
    running.delete(controller);
    path.setAttribute('d', next);
  };
  path.setAttribute('d', previous);
  const animation = gsap.to(path, {attr: {d: next}, duration: .32, ease: 'power2.out', overwrite: 'auto',
    onComplete: finish, onInterrupt: () => running.delete(controller)});
  controller = {finish: () => animation.progress(1)};
  running.add(controller);
}

export function guideStepMotion(node, direction) {
  if (reducedMotion.matches || document.hidden || !node.isConnected) return null;
  return tween(node,{x:Math.sign(direction)*20,opacity:.68},{x:0,opacity:1,lazy:false},.23,'power2.out',()=>{});
}

// Only a local surface animates. CSS/layout, focus and the action itself do not
// wait for it. Opening and closing are interruptible from the presented state.
function dialogExitMotion(node) {
  let animation;
  const run = (open, complete = () => {}) => {
    if (open) {
      run.cancel();
      complete();
      return;
    }
    if (reducedMotion.matches || document.hidden || !node.isConnected || !node.animate) {
      complete();
      return;
    }
    const opacity = getComputedStyle(node).opacity;
    node.dataset.dialogClosing = '';
    animation = node.animate([{opacity}, {opacity: 0}], {duration:95, easing:'ease-out', fill:'forwards'});
    animation.onfinish = complete;
  };
  run.cancel = () => {
    animation?.cancel();
    animation = null;
    delete node.dataset.dialogClosing;
  };
  return run;
}

export function surfaceMotion(node,profile='menu') {
  if (node instanceof HTMLDialogElement) return dialogExitMotion(node);
  let current=null;
  const run=(open,complete=()=>{})=>{
    if(reducedMotion.matches||document.hidden||!node.isConnected){run.cancel();complete();return;}
    const {y,scale,enter,exit}=profiles[typeof profile==='function'?profile():profile] || profiles.menu;
    const openPose={opacity:1,y:0,scale:1},closedPose={opacity:0,y,scale};
    const to=open?openPose:closedPose;
    const from=current?{opacity:Number(gsap.getProperty(node,'opacity')),y:Number(gsap.getProperty(node,'y')),scale:Number(gsap.getProperty(node,'scale'))}
      :open?closedPose:openPose;
    const remaining=Math.min(1,Math.max(.45,Math.abs(from.opacity-to.opacity),Math.abs(from.y-to.y)/Math.abs(y)));
    current?.cancel();current=null;
    current=tween(node,from,to,(open?enter:exit)*remaining,open?'power2.out':'power1.in',()=>{current=null;complete();});
  };
  run.cancel=()=>{current?.cancel();current=null;};
  return run;
}

// Measure the natural layout at either end. During motion the rendered height
// is the starting point for a reversal or a replacement of the open content.
export function foldMotion(panel,summary=null) {
  let current=null,targetOpen;
  const visible=()=>summary?panel.open:!panel.hidden;
  const show=open=>{
    if(summary)panel.open=open;
    else {panel.hidden=!open;panel.inert=!open;}
  };
  const height=()=>panel.getBoundingClientRect().height;
  const run=(open,{update,done,immediate=false}={})=>{
    if(!update && !immediate && open===run.isOpen()){done?.();return;}
    const original=visible();
    const from=height();
    const startOpacity=!summary&&original?Number(getComputedStyle(panel).opacity):0;
    current?.cancel();
    targetOpen=open;
    summary?.setAttribute('aria-expanded',String(open));
    update?.();
    if(immediate||!gsap||reducedMotion.matches||document.hidden||!panel.isConnected){
      show(open);
      summary?.removeAttribute('aria-expanded');
      done?.();
      return;
    }
    let to;
    const madeInert=[];
    if(summary&&!open){
      // The header uses the same geometry in both states. Measure it without
      // closing the native details, which also avoids an early toggle event.
      const style=getComputedStyle(panel);
      to=summary.getBoundingClientRect().height+parseFloat(style.paddingBlockStart)+
        parseFloat(style.paddingBlockEnd)+parseFloat(style.borderBlockStartWidth)+
        parseFloat(style.borderBlockEndWidth);
      for(const child of panel.children){
        if(child===summary||child.inert)continue;
        if(child.contains(document.activeElement))summary.focus({preventScroll:true});
        child.inert=true;
        madeInert.push(child);
      }
    }else{
      show(open);
      to=height();
      show(true);
      if(!open)panel.inert=true;
    }
    const duration=open?.24:.19;
    const ease=open?'power2.out':'power2.inOut';
    panel.style.overflow='visible clip';
    const clear=()=>{
      panel.style.removeProperty('height');
      panel.style.removeProperty('overflow');
      for(const child of madeInert)child.inert=false;
      if(!summary)gsap.set(panel,{clearProps:'opacity'});
    };
    const finish=()=>{
      running.delete(controller);
      current=null;
      show(open);
      summary?.removeAttribute('aria-expanded');
      clear();
      done?.();
    };
    const timeline=gsap.timeline({paused:true,onComplete:finish});
    const controller={
      cancel(){timeline.kill();running.delete(controller);clear();current=null;},
      finish(){timeline.progress(1);}
    };
    current=controller;
    running.add(controller);
    timeline.fromTo(panel,{height:from},{height:to,duration,ease},0);
    if(!summary)timeline.fromTo(panel,{opacity:original && update && open ? .56 : startOpacity},
      {opacity:open?1:0,duration,ease},0);
    timeline.play();
  };
  run.isOpen=()=>current?targetOpen:visible();
  run.finish=()=>current?.finish();
  return run;
}

// Delegate native disclosures so content inserted during a page's lifetime
// uses the same animation on its first interaction.
export function enhanceDisclosures(root) {
  const folds=new WeakMap();
  root.addEventListener('click',event=>{
    const summary=event.target.closest('details > summary:not(.menu-trigger)');
    if(!summary || !root.contains(summary) || event.defaultPrevented ||
        event.target.closest('button,a,input,select,textarea'))return;
    event.preventDefault();
    let fold=folds.get(summary);
    if(!fold){
      fold=foldMotion(summary.parentElement,summary);
      folds.set(summary,fold);
    }
    fold(!fold.isOpen());
  });
}
