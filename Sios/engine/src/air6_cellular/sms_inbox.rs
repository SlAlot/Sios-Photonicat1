//! Modem storage, passive delivery journal, and SIM-bound inbox identities.
use super::{Error, Result, Value, decode_inbox, unpack, write_json_atomic};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, hash_map::DefaultHasher},
    fs,
    hash::{Hash, Hasher},
    io,
    io::Write,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) const HELPER: &str = "/usr/libexec/air6-sms-mipc";
const ARCHIVE: &str = "/etc/sios-air6-sms-inbox";
const EVENTS: [&str; 2] = ["/run/sios-air6-sms-events.old", "/run/sios-air6-sms-events"];
const ACTIVE_SIM: &str = "/run/sios-air6-sms-sim";
const LOCAL_ID_START: u32 = u16::MAX as u32 + 1;
const ARCHIVE_LIMIT: usize = 2048;

#[derive(Default, Deserialize, Serialize)]
struct Archive {
    sequence: u32,
    entries: Vec<Delivery>,
}

#[derive(Deserialize, Serialize)]
struct Delivery {
    id: u32,
    pdu: String,
    deleted: bool,
}

impl Archive {
    fn add_events(&mut self, sim: &str, events: &str) -> bool {
        let mut seen: BTreeSet<_> = self.entries.iter().map(|entry| entry.pdu.clone()).collect();
        let mut changed = false;
        for line in events.lines() {
            let Some((owner, pdu)) = line.split_once(' ') else {
                continue;
            };
            if owner != sim
                || pdu.len() > 512
                || seen.contains(pdu)
                || unpack(0, pdu).is_none_or(|msg| msg["direction"] != "incoming")
            {
                continue;
            }
            let Some(id) = self.sequence.max(LOCAL_ID_START - 1).checked_add(1) else {
                break;
            };
            self.sequence = id;
            seen.insert(pdu.to_owned());
            self.entries.push(Delivery {
                id,
                pdu: pdu.to_owned(),
                deleted: false,
            });
            changed = true;
        }
        if self.entries.len() > ARCHIVE_LIMIT {
            self.entries.drain(..self.entries.len() - ARCHIVE_LIMIT);
        }
        changed
    }

    fn hide(&mut self, pdu: &str) -> bool {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.pdu == pdu && !entry.deleted)
        else {
            return false;
        };
        entry.deleted = true;
        true
    }
}

fn valid_sim(sim: &str) -> bool {
    (18..=20).contains(&sim.len()) && sim.bytes().all(|byte| byte.is_ascii_digit())
}

pub(super) fn active_sim() -> Option<String> {
    fs::read_to_string(ACTIVE_SIM)
        .ok()
        .filter(|sim| valid_sim(sim))
}

fn message_token(sim: &str, id: u32, pdu: &str) -> String {
    let mut hash = DefaultHasher::new();
    (sim, id, pdu).hash(&mut hash);
    format!("in-{id}-{:016x}", hash.finish())
}

pub(super) fn is_message_token(token: &str) -> bool {
    token
        .strip_prefix("in-")
        .and_then(|s| s.split_once('-'))
        .is_some_and(|(id, key)| {
            id.parse::<u32>().is_ok()
                && key.len() == 16
                && key.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

pub(super) struct Snapshot {
    pub(super) sim: String,
    pub(super) storage_full: Option<bool>,
    pub(super) raw: Value,
    archive: Archive,
}

impl Snapshot {
    fn parse(reply: &str) -> Option<Self> {
        let sim = reply
            .lines()
            .find_map(|line| line.strip_prefix("SIM "))
            .filter(|sim| valid_sim(sim))?;
        let storage_full = reply.lines().find_map(|line| {
            let (used, capacity) = line.strip_prefix("STORAGE ")?.split_once(' ')?;
            let (used, capacity) = (used.parse::<u16>().ok()?, capacity.parse::<u16>().ok()?);
            (capacity != 0 && used <= capacity).then_some(used == capacity)
        });
        let mut raw = decode_inbox(reply)?;
        if reply.lines().any(|line| line == "INCOMPLETE") && raw["unparsed"] == 0 {
            raw["unparsed"] = 1.into();
        }
        Some(Self {
            sim: sim.to_owned(),
            storage_full,
            raw,
            archive: Archive::default(),
        })
    }

    fn archive_path(&self) -> PathBuf {
        Path::new(ARCHIVE).join(format!("{}.json", self.sim))
    }

    fn persist(&self) -> Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(ARCHIVE)
            .map_err(|_| Error::unavailable("短信存档目录"))?;
        write_json_atomic(&self.archive_path(), &self.archive)
    }

    fn join_deliveries(&mut self) {
        let messages = self.raw["messages"]
            .as_array_mut()
            .expect("decoded message array");
        let saved: BTreeSet<_> = messages
            .iter()
            .filter_map(|msg| msg["_pdu"].as_str().map(str::to_owned))
            .collect();
        for item in &self.archive.entries {
            if !item.deleted
                && !saved.contains(&item.pdu)
                && let Some(mut msg) = unpack(item.id, &item.pdu)
            {
                msg["_pdu"] = item.pdu.clone().into();
                messages.push(msg);
            }
        }
        for msg in messages {
            if let (Some(id), Some(pdu)) = (msg["id"].as_u64(), msg["_pdu"].as_str()) {
                msg["_delete"] = message_token(&self.sim, id as u32, pdu).into();
            }
        }
    }

    pub(super) fn read(hints: &[u16]) -> Result<Self> {
        let output = Command::new("/usr/bin/timeout")
            .args([
                "-k",
                "1",
                if hints.is_empty() { "8" } else { "22" },
                HELPER,
                "snapshot",
            ])
            .args(hints.iter().take(8).map(u16::to_string))
            .output()
            .map_err(|_| Error::unavailable("AIR6 原生短信接口"))?;
        match output.status.code() {
            Some(0) => {}
            Some(3) => {
                return Err(Error::new(
                    "initializing",
                    "尚未识别到 SIM 卡，请稍后重试。",
                ));
            }
            Some(75) => return Err(Error::new("busy", "模组通道正在使用，请稍后重试。")),
            _ => return Err(Error::unavailable("AIR6 原生短信存储")),
        }
        let mut snapshot = Self::parse(&String::from_utf8_lossy(&output.stdout))
            .ok_or_else(|| Error::unavailable("AIR6 原生短信数据"))?;
        snapshot.archive = match fs::read(snapshot.archive_path()) {
            Ok(data) => {
                serde_json::from_slice(&data).map_err(|_| Error::unavailable("短信存档读取"))?
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Archive::default(),
            Err(_) => return Err(Error::unavailable("短信存档读取")),
        };
        let mut changed = false;
        for path in EVENTS {
            if let Ok(events) = fs::read_to_string(path) {
                changed |= snapshot.archive.add_events(&snapshot.sim, &events);
            }
        }
        if changed {
            snapshot.persist()?;
        }
        snapshot.join_deliveries();
        Ok(snapshot)
    }

    pub(super) fn delete(
        &mut self,
        targets: BTreeSet<String>,
    ) -> Result<(Vec<String>, Vec<String>)> {
        let mut native = Vec::new();
        let mut local = Vec::new();
        for msg in self.raw["messages"].as_array().into_iter().flatten() {
            let (Some(tag), Some(id), Some(pdu)) = (
                msg["_delete"].as_str(),
                msg["id"].as_u64(),
                msg["_pdu"].as_str(),
            ) else {
                continue;
            };
            if targets.contains(tag) {
                let entry = (id, tag.to_owned(), pdu.to_owned());
                if id < u64::from(LOCAL_ID_START) {
                    native.push(entry);
                } else {
                    local.push(entry);
                }
            }
        }
        let mut deleted = BTreeSet::new();
        let mut archived_change = false;
        if !native.is_empty() {
            let mut child = Command::new("/usr/bin/timeout")
                .args(["-k", "1", "40", HELPER, "delete"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|_| Error::unavailable("AIR6 原生短信删除"))?;
            if let Some(mut input) = child.stdin.take() {
                for (index, _, pdu) in &native {
                    if writeln!(input, "{} {index} {pdu}", self.sim).is_err() {
                        break;
                    }
                }
            }
            let output = child
                .wait_with_output()
                .map_err(|_| Error::unavailable("AIR6 原生短信删除"))?;
            let confirmed: BTreeSet<u64> = String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| line.strip_prefix("DELETED ")?.parse().ok())
                .collect();
            for (id, tag, pdu) in native {
                if confirmed.contains(&id) {
                    deleted.insert(tag);
                    archived_change |= self.archive.hide(&pdu);
                }
            }
        }
        for (_, tag, pdu) in local {
            if self.archive.hide(&pdu) {
                deleted.insert(tag);
                archived_change = true;
            }
        }
        if archived_change {
            self.persist()?;
        }
        let failed = targets.difference(&deleted).cloned().collect();
        Ok((deleted.into_iter().collect(), failed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "89860112345678901234";
    const SECOND: &str = "89860112345678901235";
    const PDU: &str = "0000038121F30000622112614365000141";

    #[test]
    fn native_snapshot_preserves_more_than_60_slots_and_checks_sim() {
        let entries: String = (0..68).map(|idx| format!("PDU {idx} {PDU}\n")).collect();
        let report = format!("TOTAL 68\nSIM {FIRST}\nSTORAGE 68 68\n{entries}");
        let snapshot = Snapshot::parse(&report).unwrap();
        assert_eq!(snapshot.raw["messages"].as_array().unwrap().len(), 68);
        assert_eq!(snapshot.storage_full, Some(true));
        assert!(Snapshot::parse(&report.replace(FIRST, "../not-a-sim")).is_none());
        assert_eq!(
            Snapshot::parse(&format!("TOTAL 0\nSIM {FIRST}\nINCOMPLETE\n"))
                .unwrap()
                .raw["unparsed"],
            1
        );
    }

    #[test]
    fn direct_delivery_is_per_sim_deduplicated_and_does_not_reappear_after_deletion() {
        let mut snapshot = Snapshot::parse(&format!("TOTAL 1\nSIM {FIRST}\nPDU 7 {PDU}")).unwrap();
        let events = format!("{SECOND} {PDU}\n{FIRST} {PDU}\n{FIRST} {PDU}\n");
        assert!(snapshot.archive.add_events(FIRST, &events));
        assert_eq!(snapshot.archive.entries.len(), 1);
        snapshot.join_deliveries();
        assert_eq!(snapshot.raw["messages"].as_array().unwrap().len(), 1);
        assert_eq!(
            snapshot.raw["messages"][0]["_delete"],
            message_token(FIRST, 7, PDU)
        );
        assert!(snapshot.archive.hide(PDU));
        assert!(!snapshot.archive.add_events(FIRST, &events));
        snapshot.raw["messages"] = serde_json::json!([]);
        snapshot.join_deliveries();
        assert_eq!(snapshot.raw["messages"], serde_json::json!([]));
    }

    #[test]
    fn delete_identity_changes_with_sim_or_slot_reuse() {
        let tag = message_token(FIRST, 7, PDU);
        assert!(is_message_token(&tag));
        assert_ne!(tag, message_token(SECOND, 7, PDU));
        assert_ne!(
            tag,
            message_token(FIRST, 7, "0000038121F30000622112614365000142")
        );
        assert!(!is_message_token("7"));
        assert!(!is_message_token("at-7"));
    }
}
