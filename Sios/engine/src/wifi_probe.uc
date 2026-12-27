// Fixed passive queries. No scan, station list, SSID or MAC leaves this adapter.
let nl = require('nl80211'), c = nl.const;
let phys = nl.request(c.NL80211_CMD_GET_WIPHY, c.NLM_F_DUMP, {split_wiphy_dump:true});
let ifs = nl.request(c.NL80211_CMD_GET_INTERFACE, c.NLM_F_DUMP);
if (type(phys) != 'array' || type(ifs) != 'array' || length(ifs) > 64 || length(filter(phys, p => p != null)) > 16) exit(1);
let global_reg = nl.request(c.NL80211_CMD_GET_REG, 0, {});
let out = {phys:{}, interfaces:{}, global_country:global_reg?.reg_alpha2};
for (let d in ifs) {
    out.interfaces[d.ifname] = {phy:d.wiphy, type:d.iftype, freq:d.wiphy_freq, width:d.channel_width, center:d.center_freq1};
}
for (let p in phys) {
    if (!p) continue;
    let ap = filter(ifs, d => d.iftype == 3 && d.wiphy == p.wiphy)[0];
    if (!ap) continue;
    let reg = nl.request(c.NL80211_CMD_GET_REG, 0, {dev:ap.ifname});
    let bands = [];
    for (let b in p.wiphy_bands) {
        if (!b || !b.freqs || length(b.freqs) > 256) continue;
        let caps = filter(b.iftype_data || [], t => t.iftypes.ap && length(t.he_cap_phy) == 11);
        push(bands, {he:length(caps) == 1 ? caps[0].he_cap_phy[0] : null, freqs:b.freqs});
    }
    out.phys[p.wiphy] = {reg, bands, split:length(p.radios || []) > 0};
}
print(out);
