// MediaTek Sios feedback ABI v1. No board names, register writes or queue IDs.
// Validate the live interface and automatic profile before renewing a lease.
pub fn window(raw: &str, cell: u32) -> Option<String> {
    let v = raw
        .split_whitespace()
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if v.len() != 25
        || cell == 0
        || v[1] != cell as u64
        || v[2] != 0
        || v[21] > 15
        || v[0] == 0
        || v[0] == v[1]
        || v[16..19].iter().any(|&x| x > 1)
    {
        return None;
    }
    let scene = v[21] | if v[16] == 1 { 8 } else { 0 };
    // Only a sampled delay alarm can trigger an independent hardware window.
    let pressure = v[16] == 1 && v[15] >= 3 && v[14] > v[13] && v[13] > 0;
    let busy = u8::from(pressure || v[3] > 0 || v[17] == 1 || v[18] == 1);
    Some(format!("{cell} {scene} {busy}\n"))
}
#[test]
fn only_current_cell_can_renew() {
    let raw = "3 8 0 1 2 3 4 5 6 7 8 9 10 0 0 0 1 0 0 0 0 2 0 0 0";
    assert_eq!(window(raw, 8).as_deref(), Some("8 10 1\n"));
    let idle = raw.replacen("3 8 0 1", "3 8 0 0", 1);
    assert_eq!(window(&idle, 8).as_deref(), Some("8 10 0\n"));
    assert_eq!(
        window(&idle.replace("10 0 0 0 1", "10 10 80 3 1"), 8).as_deref(),
        Some("8 10 1\n")
    );
    assert!(window(raw, 9).is_none() && window("off", 8).is_none());
    assert!(window(&raw.replacen("3 8 0", "3 8 2", 1), 8).is_none());
}
