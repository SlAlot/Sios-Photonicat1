// Passwords and message bodies remain in this tab's memory, never browser storage.
const drafts = new Map();
const forms = new WeakMap();

function values(form) {
  return Object.fromEntries([...form.elements].filter(control=>control.name && control.type !== 'submit')
    .map(control=>[control.name,control.type === 'checkbox' ? control.checked : control.value]));
}

function save(form) {
  const state = forms.get(form);
  if (!state) return;
  const current = values(form);
  if (JSON.stringify(current) === JSON.stringify(state.initial)) drafts.delete(state.key);
  else drafts.set(state.key,{values:current,initial:state.initial,revision:state.revision,review:state.review});
  form.dispatchEvent(new Event('draftchange'));
}

export function retainDraft(form, key, revision = '') {
  const initial = values(form);
  const draft = drafts.get(key);
  forms.set(form,{key,initial,revision,review:!!draft && (draft.review || draft.revision !== revision)});
  if (draft) for (const control of form.elements) {
    if (!Object.hasOwn(draft.values,control.name)) continue;
    if (draft.initial && draft.values[control.name] === draft.initial[control.name]) continue;
    if (control.type === 'checkbox') control.checked = draft.values[control.name];
    else control.value = draft.values[control.name];
  }
  form.addEventListener('input',()=>save(form));
  form.addEventListener('change',()=>save(form));
  if (draft) save(form);
  return draft ? (forms.get(form).review ? '已恢复未保存的修改；设备配置已有变化，请核对后保存。' : '已恢复未保存的修改。') : '';
}

export function acceptDraft(form, revision) {
  const state = forms.get(form);
  if (!state) return;
  drafts.delete(state.key);
  state.initial = values(form);
  state.review = false;
  if (revision != null) state.revision = revision;
  form.dispatchEvent(new Event('draftchange'));
}

export function hasFormDraft(form) { return drafts.has(forms.get(form)?.key); }
export function hasDraftConflict(form) { return forms.get(form)?.review === true; }

export function discardDraft(form) {
  const state = forms.get(form);
  if (!state) return;
  state.review = false;
  for (const control of form.elements) if (Object.hasOwn(state.initial,control.name)) {
    if (control.type === 'checkbox') control.checked = state.initial[control.name];
    else control.value = state.initial[control.name];
  }
  save(form);
}

// Adopt current device values only for fields the user has not edited. Updating
// the baseline also makes "discard" restore the actual device configuration.
export function rebaseDraft(form, initial, revision) {
  const state = forms.get(form);
  if (!state) return;
  const current = values(form);
  for (const control of form.elements) if (Object.hasOwn(initial,control.name) &&
    current[control.name] === state.initial[control.name]) {
    if (control.type === 'checkbox') control.checked = initial[control.name];
    else control.value = initial[control.name];
  }
  state.initial = initial;
  state.revision = revision;
  state.review = false;
  save(form);
}

export function hasDrafts() { return drafts.size > 0; }
export function clearDrafts() { drafts.clear(); }
