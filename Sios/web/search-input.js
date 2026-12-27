import {el,icon} from './ui.js';

export function searchInput(label,placeholder,clearLabel,initial=''){
  const input=el('input',{type:'text',role:'searchbox',inputmode:'search',enterkeyhint:'search',value:initial,placeholder,'aria-label':label,autocomplete:'off',spellcheck:false});
  const clear=el('button',{type:'button',class:'directory-clear','aria-label':clearLabel,title:clearLabel,hidden:!initial,onclick:()=>{
    input.value='';input.dispatchEvent(new Event('input',{bubbles:true}));input.focus({preventScroll:true});
  }},icon('circle-x'));
  input.addEventListener('input',()=>{clear.hidden=!input.value;});
  return {root:el('div',{class:'directory-input'},icon('search'),input,clear),input,clear};
}
