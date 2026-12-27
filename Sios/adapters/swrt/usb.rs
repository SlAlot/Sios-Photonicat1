use super::*;
use sha2::{Digest, Sha256};
pub fn external(path: &Path) -> bool {
    path.canonicalize().is_ok_and(|dev| {
        dev.ancestors().any(|p| {
            p.join("of_node/sios,external-usb").is_file()
                || p.join("of_node/extcon").is_file()
                    && fs::read(p.join("of_node/dr_mode")).is_ok_and(|s| s.starts_with(b"host"))
        })
    })
}
pub fn status() -> Result<Value> {
    let network = call("uci", "get", json!({"config":"network"}))?;
    let n = network["values"].as_object().ok_or_else(offline)?;
    let mode = if n.contains_key("sios_usb") { "uplink" } else { "storage" };
    let revision = format!("{:x}", Sha256::digest(network.to_string().as_bytes()));
    Ok(json!({"mode":mode,"revision":revision,"output":false,"bridged":false}))
}
#[test]
fn rejects_internal_bus() {
    let root = std::env::temp_dir().join(format!("pcat-ports-{}", std::process::id()));
    let node = root.join("of_node");
    fs::create_dir_all(&node).unwrap();
    fs::write(node.join("dr_mode"), b"host\0").unwrap();
    assert!(!external(&root));
    fs::write(node.join("extcon"), [1]).unwrap();
    assert!(external(&root));
    fs::remove_file(node.join("extcon")).unwrap();
    fs::write(node.join("dr_mode"), b"otg").unwrap();
    assert!(!external(&root));
    fs::write(node.join("sios,external-usb"), []).unwrap();
    assert!(external(&root));
    fs::remove_dir_all(root).unwrap();
    for mode in ["output", "ethernet", "storage"] {
        assert!(super::handle("hardware_save", &json!({"section":"usb","mode":mode,"confirm":true}), "", |_| true).is_err());
    }
}
