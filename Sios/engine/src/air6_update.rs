//! Native AIR6 system image upload. The platform validates and writes the same system to both slots.
use crate::platform::{Error, Result, access, run};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::{
    fs::{DirBuilderExt, OpenOptionsExt},
    io::{AsRawFd, FromRawFd},
};
use std::path::Path;
use std::process::{Command, Stdio};

const DIR: &str = "/tmp/sios-air6-update";
const IMAGE: &str = "/tmp/sios-air6-update/firmware.bin";
const PARTIAL: &str = "/tmp/sios-air6-update/upload.part";
const RECORD: &str = "/tmp/sios-air6-update/record.json";
const RECORD_NEW: &str = "/tmp/sios-air6-update/record.new";
const VALIDATOR: &str = "/usr/share/air6-upgrade/tar.uc";
const MAX_BYTES: u64 = 280_000_000;
const ONLINE: &str = "/tmp/sios-air6-update/online.json";
const MANIFEST: &str = "/tmp/sios-air6-update/system-update.json";
const SIGNATURE: &str = "/tmp/sios-air6-update/system-update.json.sig";
const RELEASE_KEY: &str = "/tmp/sios-air6-update/system-release.pub";
const REPO: &str = "https://github.com/SlAlot/Sios-SoftBank-Air-6/releases";
const ACCELERATED_ENDPOINTS: &[&str] = &["https://gh-proxy.com/", ""];
const STABLE_CHANNEL: &str = "immortalwrt-stable";
const TEST_CHANNEL: &str = "immortalwrt-testing";
// Older updaters write one slot. Their latest-release URLs must not discover A/B images.
const MANIFEST_ASSET: &str = "system-update-ab.json";
const FIRMWARE_ASSET: &str = "Sios-SoftBank-Air-6-AB-sysupgrade.bin";

#[derive(Clone, Deserialize, Serialize)]
struct Release {
    board: String,
    version: String,
    sha256: String,
    size: u64,
    notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    published_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    channel: Option<String>,
}

impl Release {
    fn presentation(&self) -> Value {
        json!({"version":self.version,"size":self.size,"notes":self.notes,
               "published_at":self.published_at})
    }

    fn valid(&self) -> bool {
        self.board == "softbank,air6"
            && version(&self.version).is_some()
            && hash_format(&self.sha256)
            && self.size > 0
            && self.size <= MAX_BYTES
            && self.notes.len() <= 4096
    }

    fn matches_channel(&self, channel: Option<&str>) -> bool {
        self.valid() && self.channel.as_deref() == channel
    }

    fn newer(&self) -> bool {
        version(&self.version) > version(crate::VERSION)
    }
}

pub(super) fn version(value: &str) -> Option<[u32; 3]> {
    let mut parts = value.split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        let part = parts.next()?;
        if part.is_empty()
            || part.len() > 6
            || (part.len() > 1 && part.starts_with('0'))
            || !part.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

#[derive(Deserialize, Serialize)]
struct Online {
    source: String,
    phase: String,
    message: String,
    release: Option<Release>,
}

impl Default for Online {
    fn default() -> Self {
        Self {
            source: "proxy".into(),
            phase: "idle".into(),
            message: "检查 GitHub 上的签名固件。".into(),
            release: None,
        }
    }
}

impl Online {
    fn busy(&self) -> bool {
        matches!(self.phase.as_str(), "checking" | "downloading" | "verifying")
    }
    fn set(&mut self, phase: &str, message: &str) -> Result<()> {
        self.phase = phase.into();
        self.message = message.into();
        let draft = format!("{ONLINE}.new");
        let bytes = serde_json::to_vec(self).map_err(|_| Error::unavailable("在线更新状态"))?;
        fs::write(&draft, bytes)
            .and_then(|_| fs::rename(&draft, ONLINE))
            .map_err(|_| Error::unavailable("在线更新状态"))
    }
    fn load() -> Self {
        fs::read(ONLINE)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
    fn endpoints(&self) -> &'static [&'static str] {
        if self.source == "github" {
            &[""]
        } else {
            ACCELERATED_ENDPOINTS
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Stage {
    owner: String,
    size: u64,
    slot: String,
    sha256: String,
    phase: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    keep: bool,
}

fn compatible() -> bool {
    crate::air6::firmware() && std::path::Path::new(VALIDATOR).is_file()
}

fn channel() -> Option<&'static str> {
    let marker = fs::read_to_string("/etc/sios/air6-update-channel").ok()?;
    match marker.trim() {
        STABLE_CHANNEL => Some(STABLE_CHANNEL),
        TEST_CHANNEL => Some(TEST_CHANNEL),
        _ => None,
    }
}

fn online_available() -> bool {
    channel() != Some(TEST_CHANNEL)
}

fn require_online() -> Result<()> {
    if online_available() {
        Ok(())
    } else {
        Err(Error::new(
            "unsupported",
            "ImmortalWrt 测试版使用本地固件更新。",
        ))
    }
}

fn invalid(message: &str) -> Error {
    Error::new("invalid_image", message)
}

pub(crate) fn lock() -> Result<File> {
    match fs::DirBuilder::new().mode(0o700).create(DIR) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(_) => return Err(Error::unavailable("固件暂存")),
    }
    let meta = fs::symlink_metadata(DIR).map_err(|_| Error::unavailable("固件暂存"))?;
    use std::os::unix::fs::MetadataExt;
    if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o077 != 0 {
        return Err(Error::unavailable("固件暂存"));
    }
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(format!("{DIR}/lock"))
        .map_err(|_| Error::unavailable("固件暂存"))?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(Error::new("busy", "另一个页面正在处理固件。"));
    }
    Ok(file)
}

// Serialize Sios system and modem writes across their detached workers.
pub(crate) fn modem_flash_guard() -> Result<File> {
    let guard = lock()?;
    if load()?.is_some_and(|stage| stage.phase == "installing") {
        return Err(Error::new("busy", "整机固件正在安装。"));
    }
    Ok(guard)
}

fn load() -> Result<Option<Stage>> {
    match fs::read(RECORD) {
        Ok(data) => serde_json::from_slice(&data)
            .map(Some)
            .map_err(|_| Error::unavailable("固件状态")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(Error::unavailable("固件状态")),
    }
}

fn save(stage: &Stage) -> Result<()> {
    let bytes = serde_json::to_vec(stage).map_err(|_| Error::unavailable("固件状态"))?;
    fs::write(RECORD_NEW, bytes)
        .and_then(|_| fs::rename(RECORD_NEW, RECORD))
        .map_err(|_| Error::unavailable("固件状态"))
}

fn remove(path: &str) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Error::unavailable("固件暂存")),
    }
}

fn hash_format(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn report(stage: &Stage) -> Value {
    json!({"phase":stage.phase, "size":stage.size, "slot":stage.slot, "sha256":stage.sha256})
}

pub fn status(session: &str) -> Result<Value> {
    let supported = compatible();
    let allowed = supported && crate::maintenance::permit(session, "ubus", "sios", "ota")?;
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok();
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let boot_slot = cmdline.split_whitespace()
        .find_map(|field| field.strip_prefix("bootslot="))
        .filter(|slot| matches!(*slot, "a" | "b"));
    let stage = load()?;
    let available = online_available();
    let mut online = if available {
        Online::load()
    } else {
        Online {
            message: "ImmortalWrt 测试版使用本地固件更新。".into(),
            ..Online::default()
        }
    };
    if online.busy() {
        if let Ok(_guard) = lock() {
            online = Online::load();
            if online.busy() {
                online.set("failed", "在线更新中断，请重新检查。")?;
            }
        }
    }
    let occupied = stage
        .as_ref()
        .is_some_and(|record| record.phase == "installing");
    let owned = stage.as_ref().filter(|record| record.owner == session);
    let (phase, message) = if occupied {
        ("installing", "正在安装固件，等待设备重启。")
    } else if online.busy() && allowed {
        (online.phase.as_str(), online.message.as_str())
    } else if let Some(record) = owned {
        match record.phase.as_str() {
            "ready" => ("ready", "本地固件已通过兼容性预检，请确认安装设置。"),
            _ => ("failed", "安装准备失败，请重新上传并校验固件。"),
        }
    } else if !supported {
        ("idle", "设备没有提供 Air 6 固件校验服务。")
    } else if !allowed {
        ("idle", "此账号没有安装固件的权限。")
    } else {
        (online.phase.as_str(), online.message.as_str())
    };
    let release = owned
        .map(|record| {
            let mut staged = json!({
                "local":record.version.is_none(), "staged":true, "version":record.version,
                "sha256":record.sha256,"size":record.size,"slot":record.slot
            });
            // Only use signed release metadata for the staged image it describes.
            if let Some(release) = online.release.as_ref().filter(|release|
                record.version.as_deref() == Some(release.version.as_str()) && record.sha256 == release.sha256)
            {
                staged["notes"] = json!(release.notes);
                staged["published_at"] = json!(release.published_at);
            }
            staged
        })
        .or_else(|| online.release.as_ref().map(Release::presentation));
    // Sample the worker's existing temporary file only on status reads.
    // Local uploads use the same path and must never report online progress.
    let downloaded = if phase == "downloading" && owned.is_none() && allowed {
        fs::metadata(PARTIAL).ok().filter(|m| m.is_file()).map(|m| m.len())
    } else {
        None
    };
    let eligible =
        allowed && owned.is_none() && online.release.as_ref().is_some_and(Release::newer);
    Ok(json!({
        "current":crate::VERSION,"currentLabel":format!("Sios {}", crate::VERSION),
        "source":online.source,"eligible":eligible,"online":supported && available,
        "allowed":allowed,"localUpload":true,"keepConfig":supported,"max_bytes":MAX_BYTES,"release":release,
        "bootId":boot.as_deref().map(str::trim),"bootSlot":boot_slot,
        "settingsRestored":Path::new("/etc/sios-ota-restored").is_file(),
        "downloaded_bytes":downloaded, "state":{"phase":phase,"message":message}
    }))
}

fn image_details(path: &str) -> Result<(String, String)> {
    let raw = run("/usr/bin/ucode", &[VALIDATOR, "check", path])
        .map_err(|_| invalid("固件格式、镜像头或分区布局不符。请选择这台 Air 6 的系统升级包。"))?;
    let plan: Value = serde_json::from_str(&raw).map_err(|_| Error::unavailable("固件校验"))?;
    let images = plan["images"].as_array().filter(|images| images.len() == 2);
    let has = |name| images.is_some_and(|images| images.iter().any(|item| item["file"] == name));
    if !has("boot.img") || !has("rootfs.img") {
        return Err(invalid(
            "Sios 系统升级包须同时包含 boot.img 和 rootfs.img，且只包含这两项。",
        ));
    }
    let slot = plan["slot"]
        .as_str()
        .filter(|value| matches!(*value, "a" | "b"))
        .ok_or_else(|| Error::unavailable("启动槽位"))?;
    let sha256 = plan["archive_sha256"]
        .as_str()
        .filter(|s| hash_format(s))
        .ok_or_else(|| Error::unavailable("固件校验"))?;
    run("/sbin/sysupgrade", &["-T", "-n", path])
        .map_err(|_| invalid("OpenWrt 的平台预检未通过，请核对 Air 6 固件。"))?;
    Ok((slot.into(), sha256.into()))
}

pub fn upload() -> Result<Value> {
    if !compatible()
        || std::env::var("REQUEST_METHOD").as_deref() != Ok("POST")
        || std::env::var("CONTENT_TYPE").as_deref() != Ok("application/octet-stream")
    {
        return Err(invalid("固件上传请求格式不正确。"));
    }
    let header = std::env::var("HTTP_AUTHORIZATION").map_err(|_| Error::session())?;
    let session = header.strip_prefix("Bearer ").ok_or_else(Error::session)?;
    access(session, "ota")?;
    let len = std::env::var("CONTENT_LENGTH")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| *n > 0 && *n <= MAX_BYTES)
        .ok_or_else(|| invalid("固件文件大小超出设备支持范围。"))?;
    let _guard = lock()?;
    if load()?.is_some_and(|stage| stage.phase == "installing") {
        return Err(Error::new("busy", "固件安装已开始。"));
    }
    if Online::load().busy() {
        return Err(Error::new("busy", "在线更新正在处理固件。"));
    }
    remove(PARTIAL)?;
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(PARTIAL)
            .map_err(|_| Error::unavailable("固件暂存"))?;
        let copied = io::copy(&mut io::stdin().lock().take(len), &mut file)
            .map_err(|_| Error::unavailable("固件上传"))?;
        if copied != len {
            return Err(invalid("固件上传不完整。"));
        }
        drop(file);
        let (slot, sha256) = image_details(PARTIAL)?;
        access(session, "ota")?;
        let stage = Stage {
            owner: session.into(),
            size: len,
            slot,
            sha256,
            phase: "ready".into(),
            keep: false,
            version: None,
        };
        remove(RECORD)?;
        fs::rename(PARTIAL, IMAGE).map_err(|_| Error::unavailable("固件暂存"))?;
        save(&stage)?;
        Ok(report(&stage))
    })();
    let _ = remove(PARTIAL);
    result
}

pub fn action(session: &str, args: &Value) -> Result<Value> {
    if !compatible() {
        return Err(crate::air6::unsupported());
    }
    let guard = lock()?;
    if matches!(
        args["action"].as_str(),
        Some("check" | "source" | "download")
    ) {
        return start_online(session, args, &guard);
    }
    if Online::load().busy() {
        return Err(Error::new("busy", "在线更新正在处理固件。"));
    }
    let mut stage = load()?
        .filter(|stage| stage.owner == session)
        .ok_or_else(|| invalid("请在本次登录中重新上传并校验固件。"))?;
    if stage.phase == "installing" {
        return Err(Error::new("busy", "固件安装已开始。"));
    }
    if args["action"] == "discard" {
        remove(RECORD)?;
        remove(IMAGE)?;
        return Ok(json!({"discarded":true}));
    }
    let keep = args["keep"].as_bool()
        .ok_or_else(|| invalid("请选择保留 Sios 设置或恢复默认设置。"))?;
    if args["action"] != "install"
        || stage.phase != "ready"
        || args["sha256"].as_str() != Some(&stage.sha256)
    {
        return Err(invalid("请确认待安装的已校验固件。"));
    }
    let _config = crate::config::lock()?;
    crate::config::idle(crate::config::Scope::Backup)?;
    stage.phase = "installing".into();
    stage.keep = keep;
    save(&stage)?;
    let child = Command::new("/usr/libexec/rpcd/sios")
        .arg("install-air6-firmware")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if child.is_err() {
        stage.phase = "failed".into();
        save(&stage)?;
        return Err(Error::unavailable("固件安装"));
    }
    Ok(report(&stage))
}

fn start_online(session: &str, args: &Value, guard: &File) -> Result<Value> {
    require_online()?;
    let mut online = Online::load();
    if online.busy() || load()?.is_some_and(|stage| stage.phase == "installing") {
        return Err(Error::new("busy", "更新任务正在执行。"));
    }
    match args["action"].as_str() {
        Some("source") => {
            online.source = match args["source"].as_str() {
                Some("github") => "github",
                Some("proxy") => "proxy",
                _ => return Err(invalid("请选择可用的更新来源。")),
            }
            .into();
            online.release = None;
            online.set("idle", "更新来源已切换，请检查更新。")?;
            return Ok(json!({"source": online.source}));
        }
        Some("check") => {
            online.release = None;
            online.set("checking", "正在检查签名更新清单。")?;
        }
        Some("download") if online.release.as_ref().is_some_and(Release::newer) => {
            remove(PARTIAL)?;
            online.set("downloading", "正在下载并验证固件。")?;
        }
        _ => return Err(invalid("请先检查可用的更新。")),
    }
    let fd = guard.as_raw_fd();
    let mut worker = Command::new("/usr/libexec/rpcd/sios");
    worker
        .args(["air6-system-update-worker", &fd.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    use std::os::unix::process::CommandExt;
    unsafe {
        worker.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) < 0 || libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    use std::io::Write;
    let started = worker.spawn().and_then(|mut child| {
        child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing worker input"))?
            .write_all(session.as_bytes())
    });
    if started.is_err() {
        online.set("failed", "无法启动在线更新。")?;
        return Err(Error::unavailable("在线更新"));
    }
    Ok(json!({"phase":online.phase}))
}

fn fetch(url: &str, file: &Path, max: u64, seconds: &str) -> io::Result<u64> {
    let mut child = Command::new("/usr/bin/timeout")
        .args([
            "-k",
            "3",
            seconds,
            "/usr/bin/curl", "-q", "-fsSL", "--proto", "=https",
            "--proto-redir", "=https", "--max-redirs", "5",
            "--connect-timeout", "6", "--speed-limit", "1024", "--speed-time", "15",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stream = child.stdout.take().expect("piped stdout");
    let result =
        File::create(file).and_then(|mut out| io::copy(&mut stream.take(max + 1), &mut out));
    if !matches!(result, Ok(length) if length <= max) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    match result {
        Ok(length) if length > 0 && length <= max && status.success() => Ok(length),
        _ => Err(io::Error::other("download failed")),
    }
}

fn check_release(endpoints: &[&str], channel: Option<&str>) -> Result<Release> {
    let mut current = None;
    // A failed fallback must not truncate a previously verified manifest.
    // The update lock serializes the manual and notification paths.
    let candidate = "/tmp/sios-air6-update/candidate.json";
    let signature = "/tmp/sios-air6-update/candidate.json.sig";
    for prefix in endpoints {
        let timeout = if current.is_some() { "6" } else { "15" };
        let base = format!("{prefix}{REPO}/latest/download");
        if fetch(
            &format!("{base}/{MANIFEST_ASSET}"),
            Path::new(candidate),
            8192,
            timeout,
        )
        .is_err()
            || fetch(
                &format!("{base}/{MANIFEST_ASSET}.sig"),
                Path::new(signature),
                1024,
                timeout,
            )
            .is_err()
        {
            continue;
        }
        fs::write(RELEASE_KEY, include_bytes!("air6_system_release.pub"))
            .map_err(|_| Error::unavailable("更新验证公钥"))?;
        if !Command::new("/usr/bin/usign")
            .args(["-V", "-p", RELEASE_KEY, "-m", candidate, "-x", signature])
            .output()
            .is_ok_and(|output| output.status.success())
        {
            continue;
        }
        let bytes = fs::read(candidate).map_err(|_| Error::unavailable("更新清单"))?;
        if let Ok(release) = serde_json::from_slice::<Release>(&bytes) {
            if release.matches_channel(channel) {
                fs::rename(signature, SIGNATURE)
                    .and_then(|_| fs::rename(candidate, MANIFEST))
                    .map_err(|_| Error::unavailable("保存已验证的更新清单"))?;
                if release.newer() {
                    return Ok(release);
                }
                // A mirror can still have the previous valid release cached.
                current = Some(release);
            }
        }
    }
    current.ok_or_else(|| Error::new(
        "unavailable",
        "无法取得有效的签名固件清单，请核对网络或切换更新来源。",
    ))
}

// Notifications and the manual updater read the same signed release channel.
pub(super) fn notification_release() -> Result<Option<String>> {
    let _guard = lock()?;
    let channel = channel();
    let online = Online::load();
    if load()?.is_some_and(|stage| stage.phase == "installing") {
        return Err(Error::new("busy", "更新任务正在执行。"));
    }
    let release = check_release(online.endpoints(), channel)?;
    Ok(release.newer().then_some(release.version))
}

fn download_release(online: &mut Online, session: &str) -> Result<()> {
    let release = online
        .release
        .as_ref()
        .filter(|release| release.matches_channel(channel()) && release.newer())
        .cloned()
        .ok_or_else(|| invalid("请重新检查更新。"))?;
    for prefix in online.endpoints() {
        let url = format!(
            "{prefix}{REPO}/download/v{}/{FIRMWARE_ASSET}",
            release.version
        );
        remove(PARTIAL)?;
        online.set("downloading", if prefix.is_empty() {
            "正在从 GitHub 直连下载。"
        } else {
            "正在通过 gh-proxy.com 下载。"
        })?;
        let received = fetch(&url, Path::new(PARTIAL), release.size, "600");
        if !matches!(received, Ok(size) if size == release.size) {
            continue;
        }
        online.set("verifying", "正在校验固件。")?;
        let Ok((slot, sha256)) = image_details(PARTIAL) else {
            continue;
        };
        if !sha256.eq_ignore_ascii_case(&release.sha256) {
            continue;
        }
        let stage = Stage {
            owner: session.into(),
            size: release.size,
            slot,
            sha256,
            phase: "ready".into(),
            keep: false,
            version: Some(release.version.clone()),
        };
        remove(RECORD)?;
        fs::rename(PARTIAL, IMAGE).map_err(|_| Error::unavailable("固件暂存"))?;
        return save(&stage);
    }
    Err(invalid("固件下载或校验失败，请检查网络后重试。"))
}

pub fn online_worker(fd: i32) -> Result<()> {
    require_online()?;
    if fd < 3 || unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(Error::unavailable("在线更新锁"));
    }
    let _guard = unsafe { File::from_raw_fd(fd) };
    let mut session = String::new();
    io::stdin()
        .take(33)
        .read_to_string(&mut session)
        .map_err(|_| Error::session())?;
    if session.len() != 32 || !session.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::session());
    }
    let mut online = Online::load();
    let result = match online.phase.as_str() {
        "checking" => check_release(online.endpoints(), channel()).and_then(|release| {
            let newer = release.newer();
            online.release = Some(release);
            if newer {
                online.set("available", "找到可用的签名固件。")
            } else {
                online.set("current", "当前版本已是最新。")
            }
        }),
        "downloading" => {
            let result = download_release(&mut online, &session);
            let _ = remove(PARTIAL);
            result.and_then(|_| online.set("available", "在线固件已通过校验。"))
        }
        _ => return Ok(()),
    };
    if let Err(problem) = result {
        online.set("failed", problem.message())?;
    }
    Ok(())
}

pub fn install() -> Result<()> {
    // Try to acquire the lock after the RPC process releases it.
    let _guard = (0..30)
        .find_map(|_| {
            lock().ok().or_else(|| {
                std::thread::sleep(std::time::Duration::from_millis(100));
                None
            })
        })
        .ok_or_else(|| Error::unavailable("固件安装"))?;
    let mut stage = load()?
        .filter(|stage| stage.phase == "installing")
        .ok_or_else(|| Error::unavailable("固件安装"))?;
    let result = (|| {
        if stage.version.is_some() {
            require_online()?;
        }
        if !compatible() || image_details(IMAGE)? != (stage.slot.clone(), stage.sha256.clone()) {
            return Err(invalid("固件内容或启动槽位已变化。"));
        }
        let _config = crate::config::lock()?;
        crate::config::idle(crate::config::Scope::Backup)?;
        let args = if stage.keep { vec![IMAGE] } else { vec!["-n", IMAGE] };
        run("/sbin/sysupgrade", &args)?;
        Ok(())
    })();
    if result.is_err() {
        stage.phase = "failed".into();
        save(&stage)?;
    }
    result
}

#[test]
fn checks_updates_only_for_the_manifest_channel() {
    let mut release = Release {
        board: "softbank,air6".into(),
        version: "1.2.3".into(),
        sha256: "0".repeat(64),
        size: 100,
        notes: String::new(),
        published_at: None,
        channel: None,
    };
    assert!(release.matches_channel(None));
    assert!(!release.matches_channel(Some(STABLE_CHANNEL)));
    release.channel = Some(TEST_CHANNEL.into());
    assert!(release.matches_channel(Some(TEST_CHANNEL)));
    assert!(!release.matches_channel(Some(STABLE_CHANNEL)));
    release.channel = Some(STABLE_CHANNEL.into());
    assert!(release.matches_channel(Some(STABLE_CHANNEL)));
    assert!(!release.matches_channel(Some(TEST_CHANNEL)));
    assert!(!release.matches_channel(None));
}

#[test]
fn signed_release_date_survives_online_status_serialization() {
    let mut data = json!({"board":"softbank,air6","channel":"immortalwrt-stable",
        "version":"1.1.4","sha256":"0".repeat(64),"size":100,"notes":"Release"});
    let old: Release = serde_json::from_value(data.clone()).unwrap();
    assert!(old.published_at.is_none());
    data["published_at"] = json!("2026-12-18");
    let release: Release = serde_json::from_value(data).unwrap();
    assert_eq!(release.presentation()["published_at"], "2026-12-18");
}

#[test]
fn mirror_first_and_explicit_direct(){
    let mut online=Online::default();
    assert_eq!(online.endpoints(), &["https://gh-proxy.com/",""]);
    online.source="github".into();
    assert_eq!(online.endpoints(), &[""]);
}
