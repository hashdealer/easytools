//! Verification and atomic publication of results.

use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::names;

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Move `temp` into `dir` under `name` (sanitised), never replacing an existing file:
/// a name is reserved with `create_new`, then the finished file is renamed over the
/// empty placeholder. `temp` must be on the same volume as `dir`.
pub fn publish(temp: &Path, dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let name = names::safe_name(name, "download");
    for n in 0..10_000u32 {
        let candidate = if n == 0 {
            name.clone()
        } else {
            names::with_suffix(&name, n)
        };
        let target = dir.join(&candidate);
        // The candidate is a single sanitised component; refuse anything else.
        if target.parent() != Some(dir)
            || target
                .file_name()
                .map(|f| f.to_string_lossy() != candidate)
                .unwrap_or(true)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "unsafe file name",
            ));
        }
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(_) => {
                if let Err(e) = std::fs::rename(temp, &target) {
                    let _ = std::fs::remove_file(&target);
                    return Err(e);
                }
                return Ok(target);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free file name",
    ))
}

pub fn available_space(dir: &Path) -> Option<u64> {
    let mut p = dir;
    loop {
        if p.exists() {
            return fs4::available_space(p).ok();
        }
        p = p.parent()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_never_overwrites_and_stays_inside() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("Загрузки с пробелом");
        let tmp = d.path().join("t1");
        std::fs::write(&tmp, b"one").unwrap();
        let a = publish(&tmp, &out, "../../evil name.mp4").unwrap();
        assert_eq!(a, out.join("evil name.mp4"));
        std::fs::write(&tmp, b"two").unwrap();
        let b = publish(&tmp, &out, "evil name.mp4").unwrap();
        assert_eq!(b, out.join("evil name (1).mp4"));
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        assert_eq!(std::fs::read(&b).unwrap(), b"two");
        assert!(!d.path().join("evil name.mp4").exists());
    }

    #[test]
    fn sha() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x");
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(
            sha256_file(&p).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
