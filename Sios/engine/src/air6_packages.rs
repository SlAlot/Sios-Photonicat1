use crate::air6_plugin_menus::{self, MenuTree, PackageMenus};
use crate::platform::{self, Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};

const STATE: &str = "/var/run/sios-packages";
const COOKIE: &str = "sios_plugin_session";
const BRIDGE: &str = "/cgi-bin/sios-plugin-view";
const LEGACY_BRIDGE: &str = "/cgi-bin/luci";
const MAX_UPLOAD: u64 = 64 * 1024 * 1024;
const PAGE_SIZE: usize = 25;

fn invalid(message: &str) -> Error {
    Error::new("invalid_input", message)
}

fn unavailable() -> Error {
    Error::unavailable("软件包管理")
}

fn name_is_valid(name: &str) -> bool {
    air6_plugin_menus::valid_segment(name)
}

#[derive(Clone, Deserialize, Serialize)]
struct Package {
    name: String,
    version: String,
    #[serde(default)]
    description: String,
}

fn apk_query(filters: &[&str]) -> Result<Vec<Package>> {
    let output = Command::new("apk")
        .args([
            "--no-network",
            "query",
            "--format",
            "json",
            "--fields",
            "name,version,description",
        ])
        .args(filters)
        .arg("*")
        .stdin(Stdio::null())
        .output()
        .map_err(|_| unavailable())?;
    if !output.status.success() {
        return Err(Error::new("unavailable", "无法读取 APK 软件包清单。"));
    }
    serde_json::from_slice(&output.stdout).map_err(|_| unavailable())
}

fn package_page(
    mut packages: Vec<Package>,
    installed: &[Package],
    term: &str,
    page: usize,
    catalog: bool,
) -> Value {
    let versions: std::collections::HashMap<_, _> = installed
        .iter()
        .map(|pkg| (pkg.name.as_str(), pkg.version.as_str()))
        .collect();
    let terms: Vec<_> = term.split_whitespace().collect();
    packages.retain(|pkg| {
        let searchable = format!("{} {}", pkg.name, pkg.description).to_lowercase();
        terms.iter().all(|term| searchable.contains(term))
    });
    packages.sort_by(|a, b| a.name.cmp(&b.name));
    packages.dedup_by(|a, b| a.name == b.name);
    let total = packages.len();
    let last_page = total.saturating_sub(1) / PAGE_SIZE;
    let page = page.min(last_page);
    let rows: Vec<_> = packages
        .iter()
        .skip(page * PAGE_SIZE)
        .take(PAGE_SIZE)
        .map(|pkg| {
            json!({
                "name":pkg.name,
                "version":pkg.version,
                "description":pkg.description,
                "installed":versions.get(pkg.name.as_str())
            })
        })
        .collect();
    json!({"items":rows,"total":total,"page":page,"pageSize":PAGE_SIZE,"catalog":catalog})
}

pub fn list(args: &Value) -> Result<Value> {
    let installed = apk_query(&["--installed"])?;
    let term = args["query"].as_str().unwrap_or("").trim();
    if term.len() > 200 {
        return Err(invalid("搜索词过长。"));
    }
    let page = args["page"]
        .as_str()
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| invalid("页码无效。"))?;
    let mode = args["tab"].as_str().unwrap_or("available");
    let available = apk_query(&["--from", "repositories"])?;
    let catalog = !available.is_empty();
    let packages = match mode {
        "available" => available,
        "updates" => apk_query(&["--upgradable"])?,
        "installed" => installed.clone(),
        _ => return Err(invalid("未知的软件包筛选项。")),
    };
    Ok(package_page(
        packages,
        &installed,
        &term.to_lowercase(),
        page,
        catalog,
    ))
}

fn installed_manifest(name: &str) -> Option<String> {
    if !name_is_valid(name) {
        return None;
    }
    fs::read_to_string(format!("/lib/apk/packages/{name}.list")).ok()
}

fn owned_path<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let name = line.trim_start_matches('/').strip_prefix(prefix)?;
    name_is_valid(name).then_some(name)
}

fn plugin_menu(session: &str) -> Result<Value> {
    authorize_plugin_session(session)?;
    // Use the same dispatcher, dependencies and ACLs as the browser's LuCI menu.
    let output = luci_command(session, false)
        .env("REQUEST_METHOD", "GET")
        .env("REQUEST_URI", format!("{BRIDGE}/admin/menu"))
        .env("PATH_INFO", "/admin/menu")
        .env("QUERY_STRING", "")
        .env("CONTENT_LENGTH", "0")
        .stdin(Stdio::null())
        .output()
        .map_err(|_| Error::unavailable("插件菜单"))?;
    let response =
        std::str::from_utf8(&output.stdout).map_err(|_| Error::unavailable("插件菜单"))?;
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .filter(|(headers, _)| {
            headers
                .to_ascii_lowercase()
                .contains("content-type: application/json")
        })
        .ok_or_else(|| Error::unavailable("插件菜单"))?;
    if !output.status.success()
        || headers
            .lines()
            .any(|line| line.starts_with("Status: 4") || line.starts_with("Status: 5"))
    {
        return Err(Error::unavailable("插件菜单"));
    }
    serde_json::from_str(body).map_err(|_| Error::unavailable("插件菜单"))
}

pub fn plugins(session: &str, include_menus: bool) -> Result<Value> {
    let updating = job().is_some_and(|j| j.phase == "running" && j.action != "refresh");
    let menu = include_menus.then(|| plugin_menu(session)).transpose()?;
    let menu_tree = menu.as_ref().map(MenuTree::new);
    let mut cards = Vec::new();
    let mut ui_count = 0usize;
    let mut service_only_count = 0usize;
    for pkg in apk_query(&["--installed"])? {
        if Path::new("/rom/lib/apk/packages")
            .join(format!("{}.list", pkg.name))
            .is_file()
        {
            continue;
        }
        let Some(manifest) = installed_manifest(&pkg.name) else {
            continue;
        };
        let mut services: Vec<_> = manifest
            .lines()
            .filter_map(|line| owned_path(line, "etc/init.d/"))
            .collect();
        let package = PackageMenus::from_manifest(&manifest);
        let has_frontend = pkg.name.starts_with("luci-app-") || package.has_frontend();
        if !has_frontend && services.is_empty() {
            continue;
        }
        if has_frontend {
            ui_count += 1;
        } else {
            service_only_count += 1;
        }
        let Some(tree) = &menu_tree else {
            continue;
        };
        let navigation = tree.plugin(&package);
        services.sort_unstable();
        services.dedup();
        cards.push(json!({
            "name":pkg.name,"version":pkg.version,"description":pkg.description,
            "title":navigation.title,"landing":navigation.landing,
            "entries":navigation.entries,"services":services
        }));
    }
    cards.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let added = if ui_count > 0 {
        ui_count
    } else {
        service_only_count
    };
    Ok(json!({"items":cards,"added":added,"updating":updating}))
}

fn service_status(service: &str) -> Value {
    let path = format!("/etc/init.d/{service}");
    let check = |verb: &str| {
        Command::new(&path)
            .arg(verb)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    let running = platform::call("service", "list", json!({"name":service}))
        .ok()
        .and_then(|response| {
            response[service]["instances"]
                .as_object()
                .map(|instances| instances.values().any(|inst| inst["running"] == true))
        })
        .unwrap_or_else(|| check("running"));
    json!({"running":running,"enabled":check("enabled")})
}

fn service_action(args: &Value) -> Result<Value> {
    let pkg = args["package"].as_str().unwrap_or("");
    let service = args["service"].as_str().unwrap_or("");
    let manifest = installed_manifest(pkg).ok_or_else(|| invalid("软件包未安装。"))?;
    if !manifest
        .lines()
        .any(|line| owned_path(line, "etc/init.d/") == Some(service))
    {
        return Err(invalid("软件包没有此服务。"));
    }
    let verb = args["action"].as_str().unwrap_or("");
    if verb != "status" {
        if !matches!(verb, "start" | "stop" | "restart" | "enable" | "disable") {
            return Err(invalid("未知的服务操作。"));
        }
        platform::run(&format!("/etc/init.d/{service}"), &[verb])
            .map_err(|_| Error::new("service_failed", "服务未完成操作，请检查系统日志。"))?;
    }
    Ok(service_status(service))
}

#[derive(Deserialize, Serialize)]
struct Job {
    id: String,
    action: String,
    phase: String,
    pid: u32,
    message: String,
    #[serde(default)]
    menus_pending: bool,
}

fn state_path(name: &str) -> std::path::PathBuf {
    Path::new(STATE).join(name)
}

fn lock(blocking: bool) -> Result<File> {
    match fs::DirBuilder::new().mode(0o700).create(STATE) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(unavailable()),
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(state_path("lock"))
        .map_err(|_| unavailable())?;
    // The lock remains held until the caller drops the opened file.
    let flags = libc::LOCK_EX | if blocking { 0 } else { libc::LOCK_NB };
    if unsafe { libc::flock(file.as_raw_fd(), flags) } != 0 {
        return Err(Error::new("busy", "另一项软件包操作正在进行。"));
    }
    Ok(file)
}

fn job() -> Option<Job> {
    let mut job: Job = serde_json::from_slice(&fs::read(state_path("job.json")).ok()?).ok()?;
    if job.phase == "running" {
        let command = fs::read(format!("/proc/{}/cmdline", job.pid)).unwrap_or_default();
        if !command
            .split(|byte| *byte == 0)
            .any(|arg| arg == job.id.as_bytes())
        {
            job.phase = "failed".into();
            job.message = "软件包操作已中断，请重新读取清单核对结果。".into();
        }
    }
    Some(job)
}

fn write_job(job: &Job) -> Result<()> {
    let temp = state_path("job.tmp");
    let raw = serde_json::to_vec(job).map_err(|_| unavailable())?;
    fs::write(&temp, raw)
        .and_then(|()| fs::rename(temp, state_path("job.json")))
        .map_err(|_| unavailable())
}

fn require_idle() -> Result<()> {
    if job().is_some_and(|job| job.phase == "running") {
        Err(Error::new("busy", "另一项软件包操作正在进行。"))
    } else {
        Ok(())
    }
}

fn random_id() -> Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|_| unavailable())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn start(action: &str, package: &str, allow_untrusted: bool) -> Result<Value> {
    let id = random_id()?;
    let child = Command::new(std::env::current_exe().map_err(|_| unavailable())?)
        .args([
            "package-worker",
            &id,
            action,
            package,
            if allow_untrusted { "1" } else { "0" },
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| unavailable())?;
    let job = Job {
        id,
        action: action.into(),
        phase: "running".into(),
        pid: child.id(),
        message: String::new(),
        menus_pending: false,
    };
    write_job(&job)?;
    Ok(json!({"id":job.id}))
}

pub fn action(args: &Value) -> Result<Value> {
    let action = args["action"].as_str().unwrap_or("");
    let package = args["package"].as_str().unwrap_or("");
    if !matches!(action, "refresh" | "install" | "upgrade" | "remove")
        || action != "refresh" && !name_is_valid(package)
    {
        return Err(invalid("软件包操作或名称无效。"));
    }
    let _lock = lock(false)?;
    require_idle()?;
    start(action, package, false)
}

pub fn status() -> Value {
    json!({"job":job()})
}

pub fn control(args: &Value) -> Result<Value> {
    service_action(args)
}

// Compare registration directories only during a package transaction. A
// custom postinst may skip the normal LuCI cache and ACL refresh.
fn registrations() -> Vec<(std::path::PathBuf, u64, i64, i64)> {
    use std::os::unix::fs::MetadataExt;
    let mut entries = Vec::new();
    for dir in [
        "/usr/share/luci/menu.d",
        "/usr/lib/lua/luci/controller",
        "/usr/share/rpcd/acl.d",
        "/usr/libexec/rpcd",
        "/usr/lib/rpcd",
        "/usr/share/rpcd/ucode",
    ] {
        for item in fs::read_dir(dir).into_iter().flatten().flatten() {
            if let Ok(m) = item.metadata() {
                entries.push((item.path(), m.ino(), m.ctime(), m.ctime_nsec()));
            }
        }
    }
    entries.sort_unstable();
    entries
}

fn menu_cache(name: &str) -> bool {
    name == "luci-indexcache"
        || name
            .strip_prefix("luci-indexcache.")
            .and_then(|s| s.strip_suffix(".json"))
            .is_some_and(|s| s.len() == 8 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn session_object() -> Option<String> {
    let output = Command::new("/bin/ubus")
        .args(["-v", "list", "session"])
        .output()
        .ok()?;
    let text = std::str::from_utf8(&output.stdout).ok()?;
    let id = text.lines().next()?.strip_prefix("'session' @")?;
    (output.status.success() && !id.is_empty() && id.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| id.to_owned())
}

fn sync_plugins(before: Option<String>) -> bool {
    for item in fs::read_dir("/tmp").into_iter().flatten().flatten() {
        if item.file_name().to_str().is_some_and(menu_cache) {
            let _ = fs::remove_file(item.path());
        }
    }
    // A stock LuCI postinst already reloads rpcd. Avoid reloading twice.
    // SIGHUP preserves logged-in sessions and recomputes their ACLs.
    let current = session_object();
    if current.is_some() && current == before {
        let _ = Command::new("/etc/init.d/rpcd")
            .arg("reload")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    for _ in 0..24 {
        if session_object().is_some_and(|id| Some(&id) != before.as_ref())
            && Command::new("/bin/ubus")
                .args(["list", "sios"])
                .output()
                .is_ok_and(|v| v.status.success() && v.stdout.starts_with(b"sios\n"))
        {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

pub fn worker(id: &str, action: &str, package: &str, allow_untrusted: bool) -> Result<Value> {
    {
        let _lock = lock(true)?;
        if !job().is_some_and(|job| job.id == id && job.phase == "running") {
            return Err(invalid("软件包任务无效。"));
        }
    }
    let output = state_path("apk.log");
    let log = File::create(&output).map_err(|_| unavailable())?;
    let mut command = Command::new("apk");
    command.args([
        "--wait",
        "10",
        "--timeout",
        "25",
        "--no-progress",
        "--no-interactive",
    ]);
    if allow_untrusted && action == "upload" {
        command.arg("--allow-untrusted");
    }
    match action {
        "refresh" => {
            command.arg("update");
        }
        "upload" => {
            command.arg("add").arg(state_path("upload.apk"));
        }
        "install" | "upgrade" | "remove" if name_is_valid(package) => {
            command.arg(match action {
                "install" => "add",
                "remove" => "del",
                _ => "upgrade",
            });
            command.arg(package);
        }
        _ => return Err(invalid("软件包操作无效。")),
    }
    let previous = (action != "refresh").then(|| (registrations(), session_object()));
    let mut child = command
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|_| unavailable())?)
        .stderr(log)
        .spawn()
        .map_err(|_| unavailable())?;
    let succeeded = child.wait().is_ok_and(|exit| exit.success());
    if action == "upload" {
        let _ = fs::remove_file(state_path("upload.apk"));
    }
    let ready = !succeeded
        || previous
            .is_none_or(|(files, session)| files == registrations() || sync_plugins(session));
    let mut tail = Vec::new();
    if let Ok(mut file) = File::open(output) {
        let length = file.metadata().map_or(0, |meta| meta.len());
        let _ = file.seek(io::SeekFrom::Start(length.saturating_sub(4096)));
        let _ = file.take(4096).read_to_end(&mut tail);
    }
    let _lock = lock(true)?;
    if let Some(mut job) = job().filter(|job| job.id == id) {
        job.phase = if succeeded { "done" } else { "failed" }.into();
        job.message = String::from_utf8_lossy(&tail).trim().to_owned();
        job.menus_pending = !ready;
        if !ready {
            job.message
                .push_str("\n插件管理服务尚未就绪，请重新打开插件中心。");
        }
        write_job(&job)?;
    }
    Ok(Value::Null)
}

fn bearer(method: &str) -> Result<String> {
    if std::env::var("REQUEST_METHOD").as_deref() != Ok("POST") {
        return Err(invalid("此接口需要 POST 请求。"));
    }
    let header = std::env::var("HTTP_AUTHORIZATION").unwrap_or_default();
    let session = header.strip_prefix("Bearer ").ok_or_else(Error::session)?;
    platform::access(session, method)?;
    Ok(session.into())
}

pub fn upload() -> Result<Value> {
    bearer("packages_action")?;
    let bytes = std::env::var("CONTENT_LENGTH")
        .ok()
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|n| (1..=MAX_UPLOAD).contains(n))
        .ok_or_else(|| invalid("APK 文件应小于或等于 64 MB。"))?;
    let allow_untrusted = std::env::var("QUERY_STRING").as_deref() == Ok("unsigned=1");
    let _lock = lock(false)?;
    require_idle()?;
    let path = state_path("upload.apk");
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| unavailable())?;
        if io::copy(&mut io::stdin().lock().take(bytes), &mut file).ok() != Some(bytes) {
            return Err(Error::new("upload_failed", "软件包上传未完成。"));
        }
        drop(file);
        start("upload", "", allow_untrusted)
    })();
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

fn authorize_plugin_session(session: &str) -> Result<()> {
    platform::access(session, "plugins_list")?;
    let data = platform::call("session", "get", json!({"ubus_rpc_session":session}))?;
    if !data["values"]["token"].is_string() {
        platform::call(
            "session",
            "set",
            json!({
                "ubus_rpc_session":session,"values":{"token":random_id()?}
            }),
        )?;
    }
    Ok(())
}

fn luci_command(session: &str, https: bool) -> Command {
    let cookie = if https {
        "sysauth_https"
    } else {
        "sysauth_http"
    };
    let mut command = Command::new("/www/cgi-bin/luci");
    command
        .env("SCRIPT_NAME", BRIDGE)
        .env("HTTP_COOKIE", format!("{cookie}={session}"));
    command
}

fn legacy_browser_response() {
    match std::env::var("REQUEST_METHOD").as_deref() {
        Ok("GET" | "HEAD") => print!("Status: 302 Found\r\nLocation: /index.html\r\n"),
        _ => print!("Status: 405 Method Not Allowed\r\nAllow: GET, HEAD\r\n"),
    }
    print!("Cache-Control: no-store\r\nContent-Length: 0\r\n\r\n");
}

pub fn plugin_bridge(legacy: bool) {
    use std::os::unix::process::CommandExt;

    let path = std::env::var("PATH_INFO").unwrap_or_default();
    let https = std::env::var("HTTPS").as_deref() == Ok("on");
    if !legacy && (path.is_empty() || path == "/") {
        let result = bearer("plugins_list").and_then(|session| {
            authorize_plugin_session(&session)?;
            Ok(session)
        });
        match result {
            Ok(session) => {
                let secure = if https { "; Secure" } else { "" };
                print!("Status: 204 No Content\r\nCache-Control: no-store\r\n");
                for prefix in [BRIDGE, LEGACY_BRIDGE] {
                    print!(
                        "Set-Cookie: {COOKIE}={session}; Path={prefix}; HttpOnly; SameSite=Strict{secure}\r\n"
                    );
                }
                print!("\r\n");
            }
            Err(_) => print!("Status: 403 Forbidden\r\nCache-Control: no-store\r\n\r\n"),
        }
        return;
    }

    let cookies = std::env::var("HTTP_COOKIE").unwrap_or_default();
    let session = cookies
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .find_map(|(name, value)| (name == COOKIE).then_some(value));
    let Some(session) =
        session.filter(|&session| platform::access(session, "plugins_list").is_ok())
    else {
        if legacy {
            legacy_browser_response();
        } else {
            print!("Status: 403 Forbidden\r\nCache-Control: no-store\r\n\r\n");
        }
        return;
    };
    let valid = path.starts_with("/admin/")
        && !path.chars().any(char::is_control)
        && !path.split('/').any(|segment| matches!(segment, "." | ".."));
    if !valid {
        print!("Status: 404 Not Found\r\nCache-Control: no-store\r\n\r\n");
        return;
    }
    let _ = luci_command(session, https).exec();
    print!("Status: 503 Service Unavailable\r\nCache-Control: no-store\r\n\r\n");
}

pub fn reboot() -> Result<Value> {
    let _lock = lock(false)?;
    require_idle()?;
    let _firmware = crate::air6_update::lock()?;
    let _modem = crate::air6_modem_flash::required_lock()?;
    platform::call("system", "reboot", json!({}))?;
    Ok(json!({"accepted":true}))
}

#[test]
fn only_invalidate_dispatcher_indexes() {
    assert!(menu_cache("luci-indexcache.4fac0041.json"));
    assert!(menu_cache("luci-indexcache"));
    assert!(!menu_cache("luci-indexcache.myfile.json"));
    assert!(!menu_cache("luci-indexcache.4fac0041.json.bak"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_search_handles_metadata_filters_and_page_bounds() {
        let package = Package {
            name: "luci-app-example".into(),
            version: "2.0".into(),
            description: "Example Gateway".into(),
        };
        let installed = Package {
            version: "1.0".into(),
            ..package.clone()
        };
        let page = package_page(
            vec![package.clone()],
            &[installed],
            "gateway luci",
            usize::MAX,
            true,
        );
        assert_eq!(page["page"], 0);
        assert_eq!(page["items"][0]["installed"], "1.0");
        assert_eq!(
            package_page(vec![package], &[], "missing", 0, false)["total"],
            0
        );
    }
}
