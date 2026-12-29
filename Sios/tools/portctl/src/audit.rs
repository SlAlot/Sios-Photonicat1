use super::{Profile, R, read};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

// Never execute anything from the target or resolve a target link on the host.
pub(super) fn inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let p = root.join(rel).canonicalize().ok()?;
    p.starts_with(root).then_some(p)
}
fn starts(root: &Path, rel: &str) -> bool {
    let Some(name) = rel.strip_prefix("etc/init.d/") else {
        return true;
    };
    let Some(dir) = inside(root, "etc/rc.d") else {
        return false;
    };
    let Some(expected) = inside(root, rel) else {
        return false;
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.take(1024).flatten().any(|e| {
        let n = e.file_name();
        let Some(n) = n.to_str() else { return false };
        n.strip_prefix('S')
            .and_then(|v| v.strip_suffix(name))
            .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            && e.path().is_symlink()
            && e.path().canonicalize().ok().as_ref() == Some(&expected)
    })
}
fn elf(b: &[u8], arch: &str, size: u64) -> bool {
    let (class, machine) = match arch {
        "aarch64" => (2, 183),
        "arm" => (1, 40),
        "x86_64" => (2, 62),
        "mipsel" => (1, 8),
        "riscv64" => (2, 243),
        _ => return false,
    };
    if b.len() < 64
        || !b.starts_with(b"\x7fELF")
        || b[4..7] != [class, 1, 1]
        || !matches!(b[16..18], [2, 0] | [3, 0])
        || b[18..20] != [machine, 0]
    {
        return false;
    }
    let (off, entry, count) = if class == 2 {
        (u64::from_le_bytes(b[32..40].try_into().unwrap()), 56, 56)
    } else {
        (
            u32::from_le_bytes(b[28..32].try_into().unwrap()) as u64,
            32,
            44,
        )
    };
    let n = u16::from_le_bytes([b[count], b[count + 1]]) as u64;
    n > 0
        && off >= count as u64
        && b[count - 2..count] == [entry, 0]
        && off
            .checked_add(n * entry as u64)
            .is_some_and(|end| end < size)
}
pub(super) fn check(root: &Path, rel: &str, profile: &Profile) -> R<()> {
    let p = inside(root, rel).ok_or("missing or outside root")?;
    let m = p.metadata()?;
    if !m.is_file() || m.len() == 0 {
        return Err("empty or non-file".into());
    }
    if rel == "www-sios/index.html" {
        let html = String::from_utf8(read(&p)?)?;
        let src = html
            .split("src=\"")
            .skip(1)
            .filter_map(|s| s.split('"').next())
            .map(|s| s.split('?').next().unwrap().trim_start_matches("./"))
            .find(|s| *s == "app.js" || s.starts_with("modules-") && s.ends_with("/app.js"))
            .ok_or("missing app entry")?;
        if !html.contains("<html")
            || src.contains("..")
            || !src
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-./_".contains(&c))
        {
            return Err("invalid web entry".into());
        }
        let app = inside(root, &format!("www-sios/{src}")).ok_or("missing app module")?;
        if !app.is_file() || app.metadata()?.len() == 0 {
            return Err("empty app module".into());
        }
        return Ok(());
    }
    if rel.ends_with("acl.d/sios.json") {
        let acl: Value = serde_json::from_slice(&read(&p)?)?;
        for (role, method, other) in [
            ("read", "hnat_qos", "hnat_qos_save"),
            ("write", "hnat_qos_save", "hnat_qos"),
        ] {
            let grants = acl["sios"][role]["ubus"]["sios"]
                .as_array()
                .ok_or("missing grants")?;
            if grants.iter().any(|v| v == "*" || v == other)
                || grants.iter().any(|v| v == method) != (profile.scheduling == "hardware")
            {
                return Err("queue ACL mismatch".into());
            }
        }
        return Ok(());
    }
    let mut b = [0u8; 4096];
    let n = fs::File::open(&p)?.read(&mut b)?;
    let b = &b[..n];
    if rel.starts_with("usr/share/ufp/") {
        return Ok(());
    }
    if rel.starts_with("etc/hotplug.d/") {
        let text = std::str::from_utf8(b)?;
        let cmd = if profile.split_engine {
            "/usr/libexec/sios-engine observe-dhcp-client"
        } else {
            "/usr/libexec/rpcd/sios observe-dhcp-client"
        };
        if !text.lines().any(|l| {
            l.trim_start()
                .strip_prefix(cmd)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
        }) {
            return Err("wrong DHCP collector".into());
        }
        return Ok(());
    }
    if !rel.ends_with(".so") && m.permissions().mode() & 0o100 == 0 {
        return Err("owner execute bit missing".into());
    }
    if b.starts_with(b"#!")
        && (rel.starts_with("etc/init.d/")
            || matches!(
                rel,
                "usr/sbin/ufpd" | "usr/sbin/unetmsgd" | "usr/libexec/sios/hnat-qos"
            ))
    {
        let script = String::from_utf8_lossy(b);
        if !script
            .lines()
            .skip(1)
            .any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        {
            return Err("empty script".into());
        }
    } else if !elf(b, &profile.arch, m.len()) {
        return Err("invalid or wrong-architecture ELF".into());
    }
    if !starts(root, rel) {
        return Err("missing or wrong startup link".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_stubs_and_bad_links() {
        let p = Profile::load("profiles/c8.json").unwrap();
        let dir = std::env::temp_dir().join(format!("port-check-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = &dir.canonicalize().unwrap();
        let rel = "etc/init.d/test";
        fs::create_dir_all(root.join("etc/init.d")).unwrap();
        let f = root.join(rel);
        fs::write(&f, "").unwrap();
        assert!(check(root, rel, &p).is_err());
        fs::write(&f, "#!/bin/sh\nstart() { run; }\n").unwrap();
        fs::create_dir(root.join("etc/rc.d")).unwrap();
        let link = root.join("etc/rc.d/S10test");
        std::os::unix::fs::symlink("../init.d/test", &link).unwrap();
        assert!(check(root, rel, &p).is_err());
        fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(check(root, rel, &p).is_ok());
        fs::remove_file(link).unwrap();
        assert!(check(root, rel, &p).is_err());
        let bin = fs::read(std::env::current_exe().unwrap()).unwrap();
        assert!(!elf(&bin, "bad", bin.len() as u64));
        assert!(!elf(&bin[..32], "aarch64", 32));
        fs::remove_dir_all(dir).unwrap();
    }
}
