import {el} from './ui.js';

export function signalBars(level, label) {
  const accessibility=label?{role:'img','aria-label':label}:{'aria-hidden':'true'};
  return el('span',{class:'signal-neighbor-bars',...accessibility},
    [1,2,3,4].map(step=>el('i',{'data-active':step<=level||null})));
}
