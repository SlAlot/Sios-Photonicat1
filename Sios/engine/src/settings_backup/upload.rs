use crate::platform::{Error, Result};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub(super) const CHUNK_BYTES: usize = 8 * 1024;
const TTL: u64 = 10 * 60;
const MAX_UPLOADS: usize = 8;
const HEADER: usize = 28;
const ROOT: &str = "/tmp/sios-config/backup-staging";
const DOWNLOAD_ROOT: &str = "/tmp/sios-config/backup-download";

fn unavailable() -> Error {
    Error::unavailable("备份暂存")
}

fn expired() -> Error {
    Error::new("backup_upload_expired", "备份暂存已失效，请重新选择文件。")
}

fn invalid() -> Error {
    Error::new(
        "invalid_backup",
        "备份分段长度或顺序不正确，请重新选择文件。",
    )
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn open(path: &Path, mode: fn(&mut OpenOptions)) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    mode(&mut options);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

struct Upload {
    expires: u64,
    id: [u8; 16],
    total: usize,
    received: usize,
}

impl Upload {
    fn read(file: &mut File) -> Result<Self> {
        let mut header = [0; HEADER];
        file.read_exact(&mut header).map_err(|_| invalid())?;
        let total = u32::from_le_bytes(header[24..].try_into().unwrap()) as usize;
        let length = file.metadata().map_err(|_| unavailable())?.len();
        if !(1..=super::MAX_BYTES).contains(&total)
            || length < HEADER as u64
            || length > (HEADER + total) as u64
        {
            return Err(invalid());
        }
        Ok(Self {
            expires: u64::from_le_bytes(header[..8].try_into().unwrap()),
            id: header[8..24].try_into().unwrap(),
            total,
            received: length as usize - HEADER,
        })
    }

    fn token(&self) -> String {
        self.id.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn write(&self, file: &mut File, chunk: &str) -> Result<()> {
        file.write_all(&self.expires.to_le_bytes())
            .and_then(|_| file.write_all(&self.id))
            .and_then(|_| file.write_all(&(self.total as u32).to_le_bytes()))
            .and_then(|_| file.write_all(chunk.as_bytes()))
            .map_err(|_| unavailable())
    }
}

struct Store<'a> {
    root: &'a Path,
    now: u64,
}

impl Store<'_> {
    fn path(&self, session: &str) -> Result<PathBuf> {
        if !valid_id(session) {
            return Err(Error::session());
        }
        Ok(self.root.join(session))
    }

    fn begin(&self, session: &str, total: usize, chunk: &str, id: [u8; 16]) -> Result<Upload> {
        let path = self.path(session)?;
        if !(1..=super::MAX_BYTES).contains(&total) || !(1..=total).contains(&chunk.len()) {
            return Err(invalid());
        }
        fs::create_dir_all(self.root).map_err(|_| unavailable())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(self.root, fs::Permissions::from_mode(0o700))
                .map_err(|_| unavailable())?;
        }
        let mut occupied = 0;
        for entry in fs::read_dir(self.root).map_err(|_| unavailable())? {
            let entry = entry.map_err(|_| unavailable())?;
            if !entry.file_name().to_str().is_some_and(valid_id) {
                continue;
            }
            let other = entry.path();
            let live = open(&other, |options| {
                options.read(true);
            })
            .ok()
            .and_then(|mut file| Upload::read(&mut file).ok())
            .is_some_and(|upload| self.now < upload.expires);
            if !live {
                fs::remove_file(&other).map_err(|_| unavailable())?;
            } else if other != path {
                occupied += 1;
            }
        }
        if occupied >= MAX_UPLOADS {
            return Err(Error::new("busy", "设备正在检查其他备份，请稍后再试。"));
        }
        let draft = self.root.join("pending.new");
        let upload = Upload {
            expires: self.now + TTL,
            id,
            total,
            received: chunk.len(),
        };
        upload.write(
            &mut open(&draft, |options| {
                options.write(true).create(true).truncate(true);
            })
            .map_err(|_| unavailable())?,
            chunk,
        )?;
        fs::rename(draft, path).map_err(|_| unavailable())?;
        Ok(upload)
    }

    fn current(&self, session: &str, token: &str, append: bool) -> Result<(PathBuf, File, Upload)> {
        if !valid_id(token) {
            return Err(expired());
        }
        let path = self.path(session)?;
        let mut file = open(&path, |options| {
            options.read(true);
        })
        .map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                expired()
            } else {
                unavailable()
            }
        })?;
        let upload = Upload::read(&mut file)?;
        if self.now >= upload.expires {
            let _ = fs::remove_file(&path);
            return Err(expired());
        }
        if upload.token() != token {
            return Err(expired());
        }
        if append {
            file = open(&path, |options| {
                options.append(true);
            })
            .map_err(|_| unavailable())?;
        }
        Ok((path, file, upload))
    }

    fn append(
        &self,
        session: &str,
        token: &str,
        offset: usize,
        total: usize,
        chunk: &str,
    ) -> Result<Upload> {
        check_chunk(total, offset, chunk)?;
        let (_, mut file, mut upload) = self.current(session, token, true)?;
        if upload.total != total || upload.received != offset {
            return Err(invalid());
        }
        file.write_all(chunk.as_bytes())
            .map_err(|_| unavailable())?;
        upload.received += chunk.len();
        Ok(upload)
    }

    fn complete(&self, session: &str, token: &str) -> Result<String> {
        let (_, file, upload) = self.current(session, token, false)?;
        if upload.received != upload.total {
            return Err(invalid());
        }
        let mut text = String::with_capacity(upload.total);
        file.take(upload.total as u64)
            .read_to_string(&mut text)
            .map_err(|_| invalid())?;
        if text.len() != upload.total {
            return Err(invalid());
        }
        Ok(text)
    }

    fn discard(&self, session: &str, token: &str) -> Result<()> {
        let (path, file, _) = self.current(session, token, false)?;
        drop(file);
        fs::remove_file(path).map_err(|_| unavailable())
    }

    fn chunk(&self, session: &str, token: &str, offset: usize) -> Result<(String, usize)> {
        let (_, mut file, download) = self.current(session, token, false)?;
        if download.total != download.received || offset >= download.total {
            return Err(invalid());
        }
        let mut bytes = vec![0; (download.total - offset).min(CHUNK_BYTES)];
        file.seek(SeekFrom::Start((HEADER + offset) as u64))
            .and_then(|_| file.read_exact(&mut bytes))
            .map_err(|_| unavailable())?;
        if let Err(error) = std::str::from_utf8(&bytes) {
            if error.error_len().is_some() || offset + bytes.len() == download.total {
                return Err(invalid());
            }
            bytes.truncate(error.valid_up_to());
        }
        let end = offset + bytes.len();
        Ok((String::from_utf8(bytes).map_err(|_| invalid())?, end))
    }
}

fn check_chunk(total: usize, offset: usize, chunk: &str) -> Result<()> {
    if total > super::MAX_BYTES
        || !(1..=CHUNK_BYTES).contains(&chunk.len())
        || offset
            .checked_add(chunk.len())
            .is_none_or(|end| end > total)
    {
        return Err(invalid());
    }
    Ok(())
}

fn store(root: &'static str) -> Store<'static> {
    Store {
        root: Path::new(root),
        now: crate::config::uptime(),
    }
}

fn random_id() -> Result<[u8; 16]> {
    let mut id = [0; 16];
    File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut id))
        .map_err(|_| unavailable())?;
    Ok(id)
}

pub(super) fn push(
    session: &str,
    token: Option<&str>,
    offset: usize,
    total: usize,
    chunk: &str,
) -> Result<(String, usize)> {
    let store = store(ROOT);
    let upload = if let Some(token) = token {
        store.append(session, token, offset, total, chunk)?
    } else {
        if offset != 0 {
            return Err(invalid());
        }
        check_chunk(total, offset, chunk)?;
        store.begin(session, total, chunk, random_id()?)?
    };
    Ok((upload.token(), upload.received))
}

pub(super) fn read(session: &str, token: &str) -> Result<String> {
    store(ROOT).complete(session, token)
}

pub(super) fn discard(session: &str, token: &str) -> Result<()> {
    store(ROOT).discard(session, token)
}

pub(super) fn begin_download(session: &str, file: &str) -> Result<String> {
    Ok(store(DOWNLOAD_ROOT)
        .begin(session, file.len(), file, random_id()?)?
        .token())
}

pub(super) fn read_download(session: &str, token: &str, offset: usize) -> Result<(String, usize)> {
    store(DOWNLOAD_ROOT).chunk(session, token, offset)
}

pub(super) fn discard_download(session: &str, token: &str) -> Result<()> {
    store(DOWNLOAD_ROOT).discard(session, token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn only_same_session_can_finish_and_read_a_complete_upload() {
        let root = std::env::temp_dir().join(format!(
            "sios-backup-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = Store {
            root: &root,
            now: 100,
        };
        let account = "1".repeat(32);
        let text = "连接凭据";
        let token = store
            .begin(&account, text.len(), "连接", [1; 16])
            .unwrap()
            .token();
        assert!(store.complete(&account, &token).is_err());
        assert!(
            store
                .append(&account, &token, 0, text.len(), "凭据")
                .is_err()
        );
        assert!(
            store
                .append(&account, &token, 6, text.len() - 1, "凭据")
                .is_err()
        );
        assert!(
            store
                .append(&account, &token, 6, text.len(), "凭据")
                .is_ok()
        );
        assert!(
            store
                .append(&account, &token, text.len(), text.len(), "x")
                .is_err()
        );
        assert!(store.complete(&"2".repeat(32), &token).is_err());
        assert!(store.complete("../../bad", &token).is_err());
        assert_eq!(store.complete(&account, &token).unwrap(), text);
        assert!(check_chunk(super::super::MAX_BYTES + 1, 0, "x").is_err());
        assert!(check_chunk(text.len(), usize::MAX, "x").is_err());
        let later = Store {
            root: &root,
            now: 100 + TTL,
        };
        assert!(later.complete(&account, &token).is_err());
        assert!(!later.path(&account).unwrap().exists());
        let replacement = later.begin(&account, 1, "x", [3; 16]).unwrap();
        assert!(later.complete(&account, &token).is_err());
        later.discard(&account, &replacement.token()).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn download_uses_exact_utf8_offsets_and_rejects_cross_session_reads() {
        let root = std::env::temp_dir().join(format!(
            "sios-backup-download-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = Store {
            root: &root,
            now: 100,
        };
        let account = "1".repeat(32);
        let text = "a".repeat(CHUNK_BYTES - 1) + "📶备份";
        let token = store
            .begin(&account, text.len(), &text, [1; 16])
            .unwrap()
            .token();
        assert!(store.chunk(&"2".repeat(32), &token, 0).is_err());
        assert!(store.chunk(&account, &token, CHUNK_BYTES).is_err());
        assert!(store.chunk(&account, &token, text.len()).is_err());
        let (first, end) = store.chunk(&account, &token, 0).unwrap();
        assert_eq!(end, CHUNK_BYTES - 1);
        let (last, end) = store.chunk(&account, &token, end).unwrap();
        assert_eq!(end, text.len());
        assert_eq!(first + &last, text);
        store.discard(&account, &token).unwrap();
        assert!(store.chunk(&account, &token, 0).is_err());
        fs::remove_dir(root).unwrap();
    }
}
