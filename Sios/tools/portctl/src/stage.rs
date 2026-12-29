// Verify every file in a trusted build overlay against an extracted image.
// Extra files in the image are expected. Do not follow target directory links.
use super::{Digest, R, Sha256, json};
use std::{fs, io, os::unix::fs::PermissionsExt, path::Path};

fn file_hash(path: &Path) -> R<[u8; 32]> {
    let mut digest = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut digest)?;
    Ok(digest.finalize().into())
}

fn walk(stage: &Path, root: &Path, dir: &Path, digest: &mut Sha256, count: &mut usize) -> R<()> {
    if dir.components().count() > 32 {
        return Err("directory depth exceeded".into());
    }
    let mut entries = fs::read_dir(stage.join(dir))?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for file in entries {
        let rel = dir.join(file.file_name());
        let a = file.path();
        let b = root.join(&rel);
        let from = fs::symlink_metadata(&a)?;
        let to = fs::symlink_metadata(&b)
            .map_err(|_| format!("missing stage entry {}", rel.display()))?;
        if from.is_dir() && to.is_dir() {
            walk(stage, root, &rel, digest, count)?;
            continue;
        }
        *count += 1;
        digest.update(rel.as_os_str().as_encoded_bytes());
        digest.update([0]);
        if from.is_symlink() && to.is_symlink() {
            let target = fs::read_link(&a)?;
            if !target.is_absolute()
                && target == fs::read_link(&b)?
                && a.canonicalize()?.starts_with(stage)
                && b.canonicalize()?.starts_with(root)
            {
                digest.update([1]);
                digest.update(target.as_os_str().as_encoded_bytes());
                digest.update([0]);
                continue;
            }
        } else if from.is_file() && to.is_file() && from.len() == to.len() {
            let sha = file_hash(&a)?;
            let execute = from.permissions().mode() & 0o111;
            if sha == file_hash(&b)? && execute == to.permissions().mode() & 0o111 {
                digest.update([2, execute as u8]);
                digest.update(sha);
                continue;
            }
        }
        return Err(format!(
            "different content, type or executable bit: {}",
            rel.display()
        )
        .into());
    }
    Ok(())
}

pub fn compare(stage: &Path, root: &Path) -> R<()> {
    let stage = stage.canonicalize()?;
    let root = root.canonicalize()?;
    if stage.starts_with(&root) || root.starts_with(&stage) {
        return Err("use two independent trees".into());
    }
    for file in [
        "www-sios/index.html",
        "usr/share/rpcd/acl.d/sios.json",
        "usr/libexec/rpcd/sios",
    ] {
        if !stage.join(file).is_file() || stage.join(file).metadata()?.len() == 0 {
            return Err(format!("missing required stage file {file}").into());
        }
    }
    let mut digest = Sha256::new();
    let mut count = 0;
    walk(&stage, &root, Path::new(""), &mut digest, &mut count)?;
    println!(
        "{}",
        json!({"scope":"stage_content","entries":count,"stage_sha256":format!("{:x}",digest.finalize()),"runtime_verified":false})
    );
    Ok(())
}

#[test]
fn reject_mismatched_image_and_links() {
    let base = std::env::temp_dir().join(format!("sios-stage-{}", std::process::id()));
    fs::create_dir(&base).unwrap();
    let a = base.join("overlay");
    let b = base.join("image");
    for tree in [&a, &b] {
        for file in [
            "www-sios/index.html",
            "usr/share/rpcd/acl.d/sios.json",
            "usr/libexec/rpcd/sios",
        ] {
            let path = tree.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "same").unwrap();
        }
    }
    assert!(compare(&a, &b).is_ok());
    assert!(compare(&a, &a).is_err());
    let index = b.join("www-sios/index.html");
    let original = index.metadata().unwrap().permissions();
    fs::set_permissions(&index, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(compare(&a, &b).is_err());
    assert!(compare(&b, &a).is_err());
    fs::set_permissions(&index, original).unwrap();
    fs::write(&index, "diff").unwrap();
    assert!(compare(&a, &b).is_err());
    fs::remove_file(&index).unwrap();
    std::os::unix::fs::symlink(a.join("www-sios/index.html"), &index).unwrap();
    assert!(compare(&a, &b).is_err());
    fs::remove_dir_all(base).unwrap();
}
