import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';
const app = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
const source = app.slice(app.indexOf('function wirelessNetworkGroups('), app.indexOf('function temperatureBadge('));
const group = vm.runInNewContext('('+source+')', {
  bandLabels:{'2g':'2.4 GHz','5g':'5 GHz','6g':'6 GHz'},
  wirelessIsMlo:row=>row.mlo, integratedProfile:()=>true,
});
const wireless=['2g','5g'].map(band=>({band,ssid:'Test',active:true}));
const lan={wireless,controls:{bandUnifyEnabled:true}};
const enabled={supported:true,known:true,enabled:true};
assert.equal(group(lan,enabled)[0].detail,'2.4 GHz + 5 GHz · 双频合一');
assert.match(group(lan,null)[0].detail,/双频合一$/);
for(const override of [{enabled:false},{known:false},{supported:false}, {known:undefined}])
  assert.match(group(lan,{...enabled,...override})[0].detail,/双频同名$/);
wireless[1].ssid='Other';
assert.equal(group(lan,enabled).length,2);
wireless[1].ssid='Test';
wireless[1].band='6g';
assert.doesNotMatch(group(lan,enabled)[0].detail,/双频合一/);
wireless.push({band:'5g',ssid:'Test',active:true});
assert.match(group(lan,enabled)[0].detail,/三频同名$/);
wireless.forEach(row=>row.mlo=true);
assert.match(group(lan,enabled)[0].detail,/MLO$/);
