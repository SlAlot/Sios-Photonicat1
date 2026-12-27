//! Local AIR6 modem image installation with read-back and durable rollback.
use crate::platform::{Error, Result, access};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::{
    fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
    process::CommandExt,
};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BOARD: &str = "softbank,air6";
const STAGE: &str = "/tmp/sios-air6-modem-flash";
const READY: &str = "/tmp/sios-air6-modem-flash/ready.json";
const JOB: &str = "/tmp/sios-air6-modem-flash/job.json";
const BACKUP: &str = "/overlay/sios-air6-modem-flash";
const JOURNAL: &str = "/overlay/sios-air6-modem-flash/journal.json";
const MIB: u64 = 1024 * 1024;

fn error(message: impl Into<String>) -> Error {
    Error::new("modem_flash", message)
}

#[derive(Clone, Copy)]
enum ImageRole {
    Modem,
    Dsp,
}

impl ImageRole {
    fn capacity(self) -> u64 {
        match self {
            Self::Modem => 80 * MIB,
            Self::Dsp => 10 * MIB,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Modem => "Modem",
            Self::Dsp => "DSP",
        }
    }

    fn part_name(self, slot: char) -> String {
        let prefix = match self {
            Self::Modem => "md1img",
            Self::Dsp => "md1dsp",
        };
        format!("{prefix}_{slot}")
    }

    fn image(self) -> PathBuf {
        Path::new(STAGE).join(match self {
            Self::Modem => "modem.img",
            Self::Dsp => "dsp.img",
        })
    }

    fn validate(self, header: &[u8; 512], bytes: u64) -> Result<()> {
        let expected = match self {
            Self::Modem => b"md1rom",
            Self::Dsp => b"md1dsp",
        };
        let name = header[8..40].split(|&ch| ch == 0).next();
        let payload = u32::from_le_bytes(header[4..8].try_into().unwrap()) as u64;
        if header[..4] != [0x88, 0x16, 0x88, 0x58]
            || name != Some(expected.as_slice())
            || !(1..=bytes.saturating_sub(512)).contains(&payload)
        {
            return Err(error(format!(
                "{} 镜像类型不匹配，或文件不完整。",
                self.label()
            )));
        }
        Ok(())
    }
}

struct Partition {
    name: String,
    role: ImageRole,
    device: PathBuf,
}

impl Partition {
    fn backup(&self, directory: &Path) -> PathBuf {
        directory.join(&self.name)
    }
}

#[derive(Deserialize, Serialize)]
struct Stage {
    id: String,
    owner: String,
    slot: char,
    modem_hash: String,
    dsp_hash: String,
}

impl Stage {
    fn hash(&self, role: ImageRole) -> &str {
        match role {
            ImageRole::Modem => &self.modem_hash,
            ImageRole::Dsp => &self.dsp_hash,
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Job {
    phase: String,
    message: String,
    slots: String,
}

#[derive(Deserialize, Serialize)]
struct Snapshot {
    name: String,
    hash: String,
}

fn slot() -> Result<char> {
    if !crate::air6::firmware()
        || fs::read_to_string("/tmp/sysinfo/board_name")
            .ok()
            .as_deref()
            .map(str::trim)
            != Some(BOARD)
    {
        return Err(error("此功能仅适用于 SoftBank AIR6。"));
    }
    let cmdline = fs::read_to_string("/proc/cmdline").map_err(|_| error("读取启动槽失败。"))?;
    let mut slots = cmdline
        .split_ascii_whitespace()
        .filter_map(|word| word.strip_prefix("bootslot="));
    match (slots.next(), slots.next()) {
        (Some("a"), None) => Ok('a'),
        (Some("b"), None) => Ok('b'),
        _ => Err(error("无法确认当前启动槽。")),
    }
}

fn private_dir(path: &str) -> Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => (),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => (),
        Err(_) => return Err(error("无法创建设备状态目录。")),
    }
    let meta = fs::symlink_metadata(path).map_err(|_| error("无法读取设备状态目录。"))?;
    if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o077 != 0 {
        return Err(error("设备状态目录权限异常。"));
    }
    Ok(())
}

fn lock() -> Result<Option<File>> {
    private_dir(STAGE)?;
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(format!("{STAGE}/lock"))
        .map_err(|_| error("无法锁定模组操作。"))?;
    match unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } {
        0 => Ok(Some(file)),
        _ if io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock => Ok(None),
        _ => Err(error("无法锁定模组操作。")),
    }
}

fn load<T: DeserializeOwned>(path: &str) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| error("模组刷入记录损坏。")),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(error("无法读取模组刷入记录。")),
    }
}

fn save<T: Serialize>(path: &str, value: &T) -> Result<()> {
    let tmp = format!("{path}.new");
    let write = || -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        file.write_all(&serde_json::to_vec(value)?)?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        File::open(Path::new(path).parent().expect("state directory"))?.sync_all()
    };
    write().map_err(|_| error("无法保存模组状态。"))
}

fn partition(name: String, role: ImageRole) -> Result<Partition> {
    let invalid = || error(format!("无法验证模组分区 {name} 的设备与容量。"));
    let read = |file: &Path| fs::read_to_string(file).map_err(|_| invalid());
    let mut found = None;
    for entry in fs::read_dir("/sys/class/block")
        .map_err(|_| invalid())?
        .flatten()
    {
        let filename = entry.file_name();
        let Some(node) = filename.to_str() else {
            continue;
        };
        if !node
            .strip_prefix("mmcblk0p")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        let sys = entry.path();
        if !read(&sys.join("uevent"))?
            .lines()
            .any(|line| line.strip_prefix("PARTNAME=") == Some(name.as_str()))
        {
            continue;
        }
        let sectors = read(&sys.join("size"))?.trim().parse::<u64>().ok();
        let dev = read(&sys.join("dev"))?;
        let device = Path::new("/dev").join(node);
        let meta = fs::symlink_metadata(&device).map_err(|_| invalid())?;
        let actual = format!("{}:{}", libc::major(meta.rdev()), libc::minor(meta.rdev()));
        if found.is_some()
            || !meta.file_type().is_block_device()
            || dev.trim() != actual
            || sectors != Some(role.capacity() / 512)
            || read(&sys.join("ro"))?.trim() != "0"
        {
            return Err(invalid());
        }
        found = Some(Partition {
            device,
            name: name.clone(),
            role,
        });
    }
    found.ok_or_else(invalid)
}

fn transfer(from: &Path, to: &Path, len: u64, to_device: bool) -> io::Result<()> {
    let mut buf = vec![0; MIB as usize];
    let mut left = len;
    let mut input = File::open(from)?;
    let mut output = if to_device {
        OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(to)?
    } else {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(to)?
    };
    while left != 0 {
        let n = left.min(buf.len() as u64) as usize;
        input.read_exact(&mut buf[..n])?;
        output.write_all(&buf[..n])?;
        left -= n as u64;
    }
    output.sync_all()
}

fn ordered_names(active: char, both: bool) -> impl Iterator<Item = (String, ImageRole)> {
    let other = if active == 'a' { 'b' } else { 'a' };
    (if both {
        vec![other, active]
    } else {
        vec![active]
    })
    .into_iter()
    .flat_map(|slot| {
        [ImageRole::Dsp, ImageRole::Modem].map(move |role| (role.part_name(slot), role))
    })
}

fn targets(active: char, both: bool) -> Result<Vec<Partition>> {
    ordered_names(active, both)
        .map(|(name, role)| partition(name, role))
        .collect()
}

fn hash(path: &Path) -> Result<String> {
    let output = Command::new("/usr/bin/sha256sum")
        .arg(path)
        .stderr(Stdio::null())
        .output()
        .map_err(|_| error("无法校验模组镜像。"))?;
    let hash = output
        .stdout
        .split(|byte| byte.is_ascii_whitespace())
        .next();
    match hash {
        Some(value)
            if output.status.success()
                && value.len() == 64
                && value.iter().all(u8::is_ascii_hexdigit) =>
        {
            Ok(String::from_utf8_lossy(value).into_owned())
        }
        _ => Err(error("无法校验模组镜像。")),
    }
}

fn verify(path: &Path, digest: &str, message: &str) -> Result<()> {
    if hash(path)? != digest {
        return Err(error(message));
    }
    Ok(())
}

fn remove(path: impl AsRef<Path>) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(error("无法清理模组刷入文件。")),
    }
}

fn clear_stage() -> Result<()> {
    remove(READY)?;
    remove(ImageRole::Modem.image())?;
    remove(ImageRole::Dsp.image())
}

fn recovery_pending() -> Result<bool> {
    Path::new(JOURNAL)
        .try_exists()
        .map_err(|_| error("无法检查模组恢复记录。"))
}

fn job(phase: &str, slots: &str, message: impl Into<String>) -> Result<()> {
    save(
        JOB,
        &Job {
            phase: phase.into(),
            message: message.into(),
            slots: slots.into(),
        },
    )
}

fn report(active: char, session: &str, busy: bool) -> Result<Value> {
    let both = targets(active, true).is_ok();
    let stage =
        load::<Stage>(READY)?.filter(|stage| stage.owner == session && stage.slot == active);
    let job = load::<Job>(JOB)?;
    let interrupted = !busy && job.as_ref().is_some_and(|job| job.phase == "writing");
    let recovery = !busy && recovery_pending()?;
    let detected = if recovery {
        let message = job.as_ref().filter(|job| job.phase == "recovery").map_or(
            "存在尚未完成的刷入，请先恢复原镜像。",
            |job| job.message.as_str(),
        );
        Some(("recovery", message))
    } else if interrupted {
        Some(("failed", "刷入进程已中断，可重新上传镜像。"))
    } else {
        None
    };
    let (phase, message) = match (detected, job.as_ref()) {
        (Some(state), _) => state,
        (None, Some(job)) => (job.phase.as_str(), job.message.as_str()),
        _ => ("idle", ""),
    };
    Ok(json!({
        "slot": active, "both": both, "writable": both || targets(active, false).is_ok(),
        "stage": stage.map(|value| value.id),
        "busy": busy, "phase": phase, "message": message,
    }))
}

pub fn status(session: &str) -> Result<Value> {
    let active = slot()?;
    let guard = lock()?;
    report(active, session, guard.is_none())
}

pub(crate) fn required_lock() -> Result<File> {
    lock()?.ok_or_else(|| Error::new("busy", "模组正在处理镜像，请稍后重试。"))
}

fn receive(input: &mut impl Read, role: ImageRole, bytes: u64) -> Result<String> {
    let mut header = [0; 512];
    input
        .read_exact(&mut header)
        .map_err(|_| error("镜像上传不完整。"))?;
    role.validate(&header, bytes)?;
    let path = role.image();
    let result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        file.write_all(&header)?;
        let remaining = bytes - header.len() as u64;
        if io::copy(&mut input.take(remaining), &mut file)? != remaining {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        file.set_len(role.capacity())
    })();
    result.map_err(|_| error(format!("{} 镜像上传不完整或暂存失败。", role.label())))?;
    hash(&path)
}

fn upload_length(value: Option<&str>, role: ImageRole) -> Result<u64> {
    value
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|&bytes| bytes > 512 && bytes <= role.capacity() && bytes % 4 == 0)
        .ok_or_else(|| error(format!("{} 镜像大小不符合 AIR6 分区要求。", role.label())))
}

pub fn upload() -> Result<Value> {
    let active = slot()?;
    if std::env::var("REQUEST_METHOD").as_deref() != Ok("POST")
        || std::env::var("CONTENT_TYPE").as_deref() != Ok("application/octet-stream")
    {
        return Err(error("镜像上传请求格式不正确。"));
    }
    let header = std::env::var("HTTP_AUTHORIZATION").map_err(|_| Error::session())?;
    let session = header.strip_prefix("Bearer ").ok_or_else(Error::session)?;
    access(session, "modem_flash_action")?;
    let query = std::env::var("QUERY_STRING").unwrap_or_default();
    let (modem, dsp) = query
        .strip_prefix("modem_bytes=")
        .and_then(|sizes| sizes.split_once("&dsp_bytes="))
        .ok_or_else(|| error("请同时上传 Modem 和 DSP 镜像。"))?;
    let modem = upload_length(Some(modem), ImageRole::Modem)?;
    let dsp = upload_length(Some(dsp), ImageRole::Dsp)?;
    if std::env::var("CONTENT_LENGTH")
        .ok()
        .and_then(|len| len.parse().ok())
        != Some(modem + dsp)
    {
        return Err(error("镜像上传长度不匹配。"));
    }
    let _guard = required_lock()?;
    check_idle()?;
    targets(active, false)?;
    clear_stage()?;
    let mut input = io::stdin().lock();
    let received = (|| {
        let modem_hash = receive(&mut input, ImageRole::Modem, modem)?;
        let dsp_hash = receive(&mut input, ImageRole::Dsp, dsp)?;
        access(session, "modem_flash_action")?;
        let id = fs::read_to_string("/proc/sys/kernel/random/uuid")
            .map_err(|_| error("无法创建刷入任务。"))?;
        let stage = Stage {
            id: id.trim().into(),
            owner: session.into(),
            slot: active,
            modem_hash,
            dsp_hash,
        };
        remove(JOB)?;
        save(READY, &stage)
    })();
    if let Err(err) = received {
        let _ = clear_stage();
        return Err(err);
    }
    report(active, session, false)
}

fn check_idle() -> Result<()> {
    if recovery_pending()? {
        return Err(error("请先恢复原镜像。"));
    }
    if load::<Job>(JOB)?.is_some_and(|job| job.phase == "restart") {
        return Err(error("请先重启设备，使已刷入的镜像生效。"));
    }
    Ok(())
}

pub fn action(session: &str, args: &Value) -> Result<Value> {
    let active = slot()?;
    let guard = required_lock()?;
    let firmware = crate::air6_update::modem_flash_guard()?;
    let action = args["action"].as_str().unwrap_or_default();
    let slots = match action {
        "install" => {
            check_idle()?;
            let stage = load::<Stage>(READY)?.filter(|stage| {
                stage.owner == session
                    && stage.slot == active
                    && Some(stage.id.as_str()) == args["stage"].as_str()
            });
            if stage.is_none() {
                return Err(error("请先上传要刷入的两份镜像。"));
            }
            let slots = match args["slots"].as_str() {
                None | Some("") | Some("both") => "both",
                Some("current") => "current",
                _ => return Err(error("无效的刷入槽位。")),
            };
            targets(active, slots == "both")?;
            slots
        }
        "restore" if recovery_pending()? => "",
        _ => return Err(error("没有可执行的模组刷入操作。")),
    };
    let mut command =
        Command::new(std::env::current_exe().map_err(|_| error("无法启动刷入任务。"))?);
    let lock_fd = guard.as_raw_fd();
    let firmware_fd = firmware.as_raw_fd();
    command
        .args(["air6-modem-flash-worker", action])
        .arg(lock_fd.to_string())
        .arg(firmware_fd.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0
                || libc::fcntl(lock_fd, libc::F_SETFD, 0) < 0
                || libc::fcntl(firmware_fd, libc::F_SETFD, 0) < 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    job(
        "writing",
        slots,
        if action == "install" {
            "正在备份原镜像，并准备写入分区。请保持设备供电。"
        } else {
            "正在恢复原镜像。请保持设备供电。"
        },
    )?;
    if command.spawn().is_err() {
        job("failed", slots, "无法启动刷入任务，请重试。")?;
        return Err(error("无法启动模组刷入任务。"));
    }
    report(active, session, true)
}

fn write_verified(image: &Path, part: &Partition, digest: &str) -> Result<()> {
    transfer(image, &part.device, part.role.capacity(), true)
        .map_err(|_| error(format!("无法写入分区 {}。", part.name)))?;
    verify(
        &part.device,
        digest,
        &format!("分区 {} 读回校验失败。", part.name),
    )
}

fn restore(parts: &[Partition], saved: &[Snapshot], directory: &Path) -> Result<()> {
    // Verify every source before making the first recovery write.
    for (part, snapshot) in parts.iter().zip(saved) {
        let backup = part.backup(directory);
        if fs::metadata(&backup).ok().map(|meta| meta.len()) != Some(part.role.capacity()) {
            return Err(error("原镜像备份不完整。"));
        }
        verify(&backup, &snapshot.hash, "原镜像备份校验失败。")?;
    }
    let mut failed = Vec::new();
    for (part, snapshot) in parts.iter().zip(saved).rev() {
        if hash(&part.device).ok().as_deref() == Some(&snapshot.hash) {
            continue;
        }
        if write_verified(&part.backup(directory), part, &snapshot.hash).is_err() {
            failed.push(part.name.as_str());
        }
    }
    if !failed.is_empty() {
        return Err(error(format!(
            "恢复失败的分区：{}。原镜像备份已保留。",
            failed.join("、")
        )));
    }
    Ok(())
}

fn finish(parts: &[Partition]) -> Result<()> {
    remove(JOURNAL)?;
    File::open(BACKUP)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| error("无法确认模组恢复记录已清理。"))?;
    for part in parts {
        let _ = remove(part.backup(Path::new(BACKUP)));
    }
    Ok(())
}

fn install(active: char, slots: &str) -> Result<()> {
    let stage = load::<Stage>(READY)?
        .filter(|stage| stage.slot == active)
        .ok_or_else(|| error("暂存镜像不存在或启动槽已变化。"))?;
    let mut parts = targets(active, slots == "both")?;
    for role in [ImageRole::Modem, ImageRole::Dsp] {
        let image = role.image();
        if fs::metadata(&image).ok().map(|meta| meta.len()) != Some(role.capacity()) {
            return Err(error("暂存镜像大小异常，请重新上传。"));
        }
        verify(&image, stage.hash(role), "暂存镜像校验失败，请重新上传。")?;
    }
    private_dir(BACKUP)?;
    // Discard leftover backups from a completed or preflight-only attempt.
    for (name, _) in ordered_names(active, true) {
        remove(Path::new(BACKUP).join(name))?;
    }
    let mut saved = Vec::new();
    for part in &parts {
        let digest = hash(&part.device)?;
        if digest != stage.hash(part.role) {
            let backup = part.backup(Path::new(BACKUP));
            transfer(&part.device, &backup, part.role.capacity(), false)
                .map_err(|_| error("备份原镜像失败，请检查设备剩余空间。"))?;
            verify(&backup, &digest, "原镜像备份校验失败。")?;
            saved.push(Snapshot {
                name: part.name.clone(),
                hash: digest,
            });
        }
    }
    parts.retain(|part| saved.iter().any(|snapshot| part.name == snapshot.name));
    if parts.is_empty() {
        let _ = clear_stage();
        return job("done", slots, "所选槽位已是这两份镜像。");
    }
    save(JOURNAL, &saved)?;
    job("writing", slots, "正在写入并读回校验分区。请保持设备供电。")?;
    for part in &parts {
        if let Err(write_error) = write_verified(&part.role.image(), part, stage.hash(part.role)) {
            restore(&parts, &saved, Path::new(BACKUP))?;
            finish(&parts)?;
            return Err(error(format!(
                "{} 已恢复并校验原镜像。",
                write_error.message()
            )));
        }
    }
    let label = if slots == "both" {
        "A/B 双槽".into()
    } else {
        format!("{} 槽", active.to_ascii_uppercase())
    };
    job(
        "restart",
        slots,
        format!("{label}已刷入并读回校验，请重启设备。"),
    )?;
    finish(&parts)?;
    let _ = clear_stage();
    Ok(())
}

fn recover(active: char) -> Result<()> {
    private_dir(BACKUP)?;
    let saved = load::<Vec<Snapshot>>(JOURNAL)?
        .filter(|saved| !saved.is_empty() && saved.len() <= 4)
        .ok_or_else(|| error("未找到有效的恢复记录。"))?;
    let available: Vec<_> = ordered_names(active, true).collect();
    let mut parts = Vec::new();
    for snapshot in &saved {
        let (_, role) = available
            .iter()
            .find(|(name, _)| *name == snapshot.name)
            .ok_or_else(|| error("恢复记录包含异常分区。"))?;
        if parts
            .iter()
            .any(|part: &Partition| part.name == snapshot.name)
        {
            return Err(error("恢复记录包含重复分区。"));
        }
        parts.push(partition(snapshot.name.clone(), *role)?);
    }
    restore(&parts, &saved, Path::new(BACKUP))?;
    finish(&parts)?;
    let _ = clear_stage();
    job("restart", "", "原镜像已恢复并读回校验，请重启设备。")
}

pub fn worker(action: &str, lock_fd: i32, firmware_fd: i32) -> Result<()> {
    if lock_fd < 3 || firmware_fd < 3 || lock_fd == firmware_fd {
        return Err(error("模组任务未持有分区写入锁。"));
    }
    for fd in [lock_fd, firmware_fd] {
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(error("模组任务未持有分区写入锁。"));
        }
    }
    let _guard = unsafe { File::from_raw_fd(lock_fd) };
    let _firmware = unsafe { File::from_raw_fd(firmware_fd) };
    let active = slot()?;
    let state = load::<Job>(JOB)?.ok_or_else(|| error("模组任务状态不存在。"))?;
    let result = match action {
        "install" if matches!(state.slots.as_str(), "both" | "current") && !recovery_pending()? => {
            install(active, &state.slots)
        }
        "restore" => recover(active),
        _ => Err(error("模组任务状态无效。")),
    };
    if let Err(err) = result {
        job(
            if recovery_pending()? {
                "recovery"
            } else {
                "failed"
            },
            &state.slots,
            err.message(),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_both_image_types_and_declared_payload_length() {
        let mut header = [0; 512];
        header[..4].copy_from_slice(&[0x88, 0x16, 0x88, 0x58]);
        header[4..8].copy_from_slice(&1024u32.to_le_bytes());
        header[8..14].copy_from_slice(b"md1dsp");
        assert!(ImageRole::Dsp.validate(&header, 1536).is_ok());
        assert!(ImageRole::Modem.validate(&header, 1536).is_err());
        assert!(ImageRole::Dsp.validate(&header, 1532).is_err());
        header[8..14].copy_from_slice(b"md1rom");
        assert!(ImageRole::Modem.validate(&header, 1536).is_ok());
        header[..4].fill(0);
        assert!(ImageRole::Modem.validate(&header, 1536).is_err());
        assert!(upload_length(Some("10485760"), ImageRole::Dsp).is_ok());
        assert!(upload_length(Some("10485764"), ImageRole::Dsp).is_err());
        assert!(upload_length(Some("1025"), ImageRole::Modem).is_err());
    }

    #[test]
    fn dual_slot_plan_writes_the_inactive_slot_first() {
        let names = |active, dual| {
            ordered_names(active, dual)
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names('b', true),
            ["md1dsp_a", "md1img_a", "md1dsp_b", "md1img_b"]
        );
        assert_eq!(
            names('a', true),
            ["md1dsp_b", "md1img_b", "md1dsp_a", "md1img_a"]
        );
        assert_eq!(names('b', false), ["md1dsp_b", "md1img_b"]);
    }

    #[test]
    fn verifies_readback_and_restores_both_modified_partitions() {
        let dir =
            std::env::temp_dir().join(format!("sios-modem-flash-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let result = std::panic::catch_unwind(|| {
            let parts: Vec<_> = ["md1dsp_a", "md1dsp_b"]
                .map(|name| Partition {
                    name: name.into(),
                    role: ImageRole::Dsp,
                    device: dir.join(format!("{name}.block")),
                })
                .into();
            let saved: Vec<_> = parts
                .iter()
                .enumerate()
                .map(|(index, part)| {
                    let mut file = File::create(&part.device).unwrap();
                    file.set_len(part.role.capacity()).unwrap();
                    file.write_all(&[index as u8]).unwrap();
                    transfer(
                        &part.device,
                        &part.backup(&dir),
                        part.role.capacity(),
                        false,
                    )
                    .unwrap();
                    Snapshot {
                        name: part.name.clone(),
                        hash: hash(&part.device).unwrap(),
                    }
                })
                .collect();
            let image = dir.join("new.bin");
            let mut file = File::create(&image).unwrap();
            file.set_len(ImageRole::Dsp.capacity()).unwrap();
            file.write_all(b"new image").unwrap();
            let expected = hash(&image).unwrap();
            write_verified(&image, &parts[0], &expected).unwrap();
            assert!(write_verified(&image, &parts[1], &saved[1].hash).is_err());
            assert_eq!(hash(&parts[1].device).unwrap(), expected);
            restore(&parts, &saved, &dir).unwrap();
            for (part, snapshot) in parts.iter().zip(&saved) {
                assert_eq!(hash(&part.device).unwrap(), snapshot.hash);
            }
        });
        fs::remove_dir_all(&dir).unwrap();
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }
}
