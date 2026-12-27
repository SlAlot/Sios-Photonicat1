// Native backdrop material: no cloned DOM or page-wide mutation observer.
export function attachGlass(layout) {
  let frame=0;
  function paint() {
    frame=0;
    if(document.hidden||!layout.isConnected)return;
    layout.toggleAttribute('data-scrolled',window.scrollY>16);
    const viewport=window.visualViewport;
    layout.style.setProperty('--visual-height',(viewport?.height||innerHeight)+'px');
    const editing=document.activeElement?.matches('input,textarea,select,[contenteditable="true"]');
    layout.toggleAttribute('data-keyboard',!!editing&&!!viewport&&viewport.scale<=1.05&&window.innerHeight-viewport.height>150);
  }
  function schedule(){if(!frame)frame=requestAnimationFrame(paint);}
  const events=[[window,'scroll'],[window,'resize'],[document,'visibilitychange'],[document,'focusin'],[document,'focusout']];
  if(window.visualViewport)events.push([window.visualViewport,'resize']);
  for(const [target,event] of events)target.addEventListener(event,schedule,{passive:true});
  schedule();
  return ()=>{
    cancelAnimationFrame(frame);
    for(const [target,event] of events)target.removeEventListener(event,schedule);
  };
}
