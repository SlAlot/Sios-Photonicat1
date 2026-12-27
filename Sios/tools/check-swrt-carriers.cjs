// Test the installed LuCI function with synthetic rows, without opening a session.
const vm = require('node:vm');
const assert = require('node:assert/strict');
const path = require('node:path');
const file = path.join(process.argv[2], 'www/luci-static/resources/view/wlmb-server/index-v1_1_6_release.js');
const src = require('node:fs').readFileSync(file, 'utf8');
const body = src.slice(src.indexOf('cellTable: function(title, rows)'), src.indexOf('consolePage: function()'));
const table = vm.runInNewContext('({' + body + '})', {
  E: (tag, props, child) => child, card: (title, rows) => rows,
  text: (v, unit = '') => String(v) + unit, band: r => r.band
}).cellTable;
const p = {rat:'NR', role:'pcc', band:'n78', channel:640000, dlBandwidthMHz:100};
const s = {...p, channel:650000, role:'scc', active:true};
const render = xs => JSON.stringify(table('载波聚合', xs));
assert(render([p,s]).includes('合计 200 MHz'));
for (const rows of [[s], [p], [p,s,s], [p,{...s,stale:true}], [p,{...s,active:false}], [p,{...s,dlBandwidthMHz:null}]]) {
  assert(!render(rows).includes('合计'));
}
console.log('PASS LuCI cellTable: 2CC, single, missing PCC, duplicate, stale, inactive, unknown width');
