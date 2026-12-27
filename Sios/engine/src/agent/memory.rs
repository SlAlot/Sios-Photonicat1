use super::*;

pub const MEMORY_PATH: &str = "/etc/sios-ai/memory.json";
const MAX_MEMORIES: usize = 100;
const MAX_CONTENT_BYTES: usize = 1200;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct MemoryEntry {
    pub id: String,
    pub category: String,
    pub content: String,
    pub updated_at: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct MemoryStore {
    next_seq: u64,
    items: Vec<MemoryEntry>,
}

fn valid_category(raw: &str) -> &'static str {
    match raw.trim() {
        "preference" | "偏好" => "preference",
        "device" | "设备" => "device",
        "network" | "网络" => "network",
        "rule" | "规则" => "rule",
        _ => "note",
    }
}

fn load_store() -> Result<MemoryStore> {
    Ok(read::<MemoryStore>(MEMORY_PATH)?.unwrap_or_default())
}

fn save_store(store: &MemoryStore) -> Result<()> {
    write(MEMORY_PATH, store)
}

pub fn list() -> Result<Vec<MemoryEntry>> {
    let mut items = load_store()?.items;
    items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(items)
}

pub fn upsert(id_hint: &str, category_raw: &str, content_raw: &str) -> Result<MemoryEntry> {
    let clean = truncate(content_raw.trim(), MAX_CONTENT_BYTES);
    if clean.is_empty() {
        return Err(invalid("记忆内容不能为空。"));
    }
    let category = valid_category(category_raw).to_owned();
    let stamp = now();
    let mut store = load_store()?;

    let id_trimmed = id_hint.trim();
    if !id_trimmed.is_empty()
        && let Some(existing) = store.items.iter_mut().find(|m| m.id == id_trimmed)
    {
        existing.category = category;
        existing.content = clean;
        existing.updated_at = stamp;
        let out = existing.clone();
        save_store(&store)?;
        return Ok(out);
    }

    if let Some(existing) = store
        .items
        .iter_mut()
        .find(|m| m.content.eq_ignore_ascii_case(&clean))
    {
        existing.category = category;
        existing.updated_at = stamp;
        let out = existing.clone();
        save_store(&store)?;
        return Ok(out);
    }

    store.next_seq = store.next_seq.max(store.items.len() as u64) + 1;
    let id = if !id_trimmed.is_empty()
        && id_trimmed.len() <= 48
        && id_trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        id_trimmed.to_owned()
    } else {
        format!("mem-{}", store.next_seq)
    };

    let entry = MemoryEntry {
        id,
        category,
        content: clean,
        updated_at: stamp,
    };
    store.items.push(entry.clone());
    if store.items.len() > MAX_MEMORIES {
        store.items.sort_by(|a, b| a.updated_at.cmp(&b.updated_at));
        let overflow = store.items.len() - MAX_MEMORIES;
        store.items.drain(0..overflow);
    }
    save_store(&store)?;
    Ok(entry)
}

pub fn delete(id: &str) -> Result<bool> {
    let target = id.trim();
    if target.is_empty() {
        return Err(invalid("请提供要删除的记忆 ID。"));
    }
    let mut store = load_store()?;
    let before = store.items.len();
    store.items.retain(|m| m.id != target);
    let removed = store.items.len() != before;
    if removed {
        save_store(&store)?;
    }
    Ok(removed)
}

pub fn clear() -> Result<usize> {
    let mut store = load_store()?;
    let count = store.items.len();
    if count > 0 {
        store.items.clear();
        save_store(&store)?;
    }
    Ok(count)
}

pub fn prompt_block() -> String {
    let Ok(items) = list() else {
        return "（记忆库暂时无法读取）".into();
    };
    if items.is_empty() {
        return "（当前暂无已保存的独立记忆。当用户提及个人偏好、家庭设备名称、作息习惯、常用设置或要求记住任何信息时，请主动调用 memory_manage 工具写入长期记忆。）".into();
    }
    let mut lines = Vec::with_capacity(items.len());
    for item in items.iter().take(60) {
        let dt = schedule::format_local_time(item.updated_at);
        lines.push(format!(
            "- [{}] ({} | 更新于 {}): {}",
            item.id, item.category, dt, item.content
        ));
    }
    lines.join("\n")
}
