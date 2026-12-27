//! One local administrator mailbox. Persist explicit overrides only.
use super::*;
use sha2::{Digest, Sha256};
use std::{fs::DirBuilder, os::unix::fs::DirBuilderExt, path::PathBuf};
use wlmb_server::{private_store::PrivateStore, sms_read_state::ReadStore};

pub struct Disk(pub PathBuf);
impl Disk {
    fn open(&self) -> Result<PrivateStore> {
        if let Err(e) = DirBuilder::new().mode(0o700).create(&self.0) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(failure());
            }
        }
        PrivateStore::open(&self.0).map_err(|_| failure())
    }
}
impl ReadStore for Disk {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        self.open()?.load("sms-read.json").map_err(|_| failure())
    }
    fn save(&self, data: &[u8]) -> Result<()> {
        self.open()?
            .save("sms-read.json", data)
            .map_err(|_| failure())
    }
}

fn failure() -> PanelError {
    PanelError::new("SMS_READ_STATE_FAILED", 503)
}
// A slot may be reused. Bind the mark to the actual message and mailbox.
fn key(modem: &str, scope: &Value, m: &Value) -> String {
    let fields = json!([
        modem,
        scope,
        m["id"],
        m["storage"],
        m["box"],
        m["direction"],
        m["timestamp"],
        m["phone"],
        m["content"]
    ]);
    format!("{:x}", Sha256::digest(fields.to_string().as_bytes()))
}
const LIMIT: usize = 192;
fn load(store: &dyn ReadStore) -> Result<Vec<(String, bool)>> {
    let Some(raw) = store.load()? else {
        return Ok(vec![]);
    };
    let (version, rows): (u8, Vec<(String, bool)>) =
        serde_json::from_slice(&raw).map_err(|_| failure())?;
    let mut seen = std::collections::HashSet::new();
    if version != 1
        || rows.len() > LIMIT
        || rows.iter().any(|(k, _)| {
            k.len() != 64
                || !k
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                || !seen.insert(k)
        })
    {
        return Err(failure());
    }
    Ok(rows)
}
pub fn restore(
    store: &dyn ReadStore,
    modem: &str,
    scope: &Value,
    messages: &mut [Value],
) -> Result<()> {
    let rows: HashMap<_, _> = load(store)?.into_iter().collect();
    for m in messages {
        if let Some(unread) = rows.get(&key(modem, scope, m)) {
            m["unread"] = json!(unread);
            m["readStateSource"] = json!("plugin");
        }
    }
    Ok(())
}
pub fn save(
    store: &dyn ReadStore,
    modem: &str,
    scope: &Value,
    m: &Value,
    unread: bool,
) -> Result<()> {
    let mut rows = load(store)?;
    let id = key(modem, scope, m);
    if let Some(i) = rows.iter().position(|(k, _)| k == &id) {
        if rows[i].1 == unread {
            return Ok(());
        }
        rows.remove(i);
    }
    if rows.len() == LIMIT {
        rows.remove(0);
    }
    rows.push((id, unread));
    store.save(&serde_json::to_vec(&(1, rows)).map_err(|_| failure())?)
}
