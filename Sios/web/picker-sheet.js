// The sheet handle is an optional touch shortcut for Cancel. List scrolling,
// selection, keyboard focus and the desktop popover stay with the native dialog.
export function sheetDrag(top,dialog,close,reduced){
  let drag=null,frame=0,offset=0;
  const stopFrame=()=>{if(frame)cancelAnimationFrame(frame);frame=0;};
  const present=()=>{frame=0;if(!reduced.matches)dialog.style.translate='0 '+offset+'px';};
  const reset=()=>{
    stopFrame();
    drag=null;dialog.removeAttribute('data-dragging');dialog.style.removeProperty('translate');
  };
  const down=e=>{
    if(drag||!e.isPrimary||!['touch','pen'].includes(e.pointerType)||e.target.closest('button,input')||!matchMedia('(max-width:767px)').matches)return;
    drag={id:e.pointerId,x:e.clientX,y:e.clientY};dialog.setAttribute('data-dragging','');
    // Touch pointers have implicit capture on their original target.
  };
  const distance=e=>Math.max(0,e.clientY-drag.y);
  const sideways=e=>Math.abs(e.clientX-drag.x)>Math.max(10,distance(e));
  const move=e=>{
    if(e.pointerId!==drag?.id)return;
    if(sideways(e)){reset();return;}
    if(!reduced.matches){offset=Math.min(96,distance(e));if(!frame)frame=requestAnimationFrame(present);}
  };
  const up=e=>{
    if(e.pointerId!==drag?.id)return;
    if(!sideways(e)&&distance(e)>=48){stopFrame();offset=Math.min(96,distance(e));present();drag=null;close();}else reset();
  };
  const cancel=e=>{if(e.pointerId===drag?.id)reset();};
  const hidden=()=>{if(document.hidden&&drag)reset();};
  top.addEventListener('pointerdown',down);top.addEventListener('pointermove',move);
  top.addEventListener('pointerup',up);top.addEventListener('pointercancel',cancel);top.addEventListener('lostpointercapture',cancel);
  document.addEventListener('visibilitychange',hidden);
  return ()=>{document.removeEventListener('visibilitychange',hidden);reset();};
}
