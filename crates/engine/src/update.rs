//! Automatic updates of the installed package (engine, host and bundled tools).
//!
//! Only for copies installed by `installers/install.*` (`<app>/versions/<v>/easytools-engine`).
//! At most once a day while EasyTools is in use, the engine fetches the release manifest,
//! verifies its ECDSA P-256 signature against the key embedded at build time (the same key
//! the installer trusted), downloads the package for this platform, checks size and SHA-256,
//! and unpacks it next to the running version. The switch is a rename of `<app>/current`,
//! made only when no job is running; the running engine finishes its work and the next start
//! uses the new version. The previous version is kept; the host rolls back to it (and
//! records the version in `<app>/bad-versions`) if the new engine does not start.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use easytools_protocol::{self as p, UpdateState, UpdateStatus};
use futures_util::StreamExt;
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use p256::pkcs8::DecodePublicKey;
use sha2::{Digest, Sha256};

use crate::elog;

pub const PLATFORM: &str = if cfg!(all(windows, target_arch = "aarch64")) {
    "windows-arm64"
} else if cfg!(windows) {
    "windows-x64"
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    "macos-arm64"
} else if cfg!(target_os = "macos") {
    "macos-x64"
} else if cfg!(target_arch = "aarch64") {
    "linux-arm64"
} else {
    "linux-x64"
};
const EXE: &str = if cfg!(windows) { ".exe" } else { "" };
const DAY: Duration = Duration::from_secs(24 * 3600);
const MAX_MANIFEST: usize = 64 * 1024;
const MAX_PACKAGE: u64 = 2 << 30;

pub struct Updater {
    app: PathBuf,
    installed: String,
    base: String,
    key: VerifyingKey,
    interval: Duration,
    busy: AtomicBool,
    status: Mutex<UpdateStatus>,
}

#[derive(Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// (file name, size, sha256) of this platform's package.
    pub package: Option<(String, u64, String)>,
}

/// Parse a verified `release.txt` (see scripts/release/sign.mjs).
pub fn parse_release(text: &str, platform: &str) -> Result<Release, String> {
    let mut lines = text.lines();
    if lines.next() != Some("easytools-release 1") {
        return Err("unknown release manifest format".into());
    }
    let mut version = None;
    let mut package = None;
    for l in lines {
        let f: Vec<&str> = l.split(' ').collect();
        match f.as_slice() {
            ["version", v] => version = Some(v.to_string()),
            ["file", plat, name, size, sha] if *plat == platform => {
                let ok_name = name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
                let size: u64 = size.parse().map_err(|_| "bad size")?;
                if !ok_name || sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("bad package entry".into());
                }
                package = Some((name.to_string(), size, sha.to_ascii_lowercase()));
            }
            _ => {}
        }
    }
    let version = version.ok_or("no version")?;
    if !p::local::valid_version(&version) {
        return Err("bad version".into());
    }
    Ok(Release { version, package })
}

/// `a` is newer than `b`. Releases only (x.y.z); a pre-release never replaces anything.
pub fn newer(a: &str, b: &str) -> bool {
    fn parse(v: &str) -> Option<(u64, u64, u64)> {
        let mut it = v.split('.');
        let r = (
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
        );
        it.next().is_none().then_some(r)
    }
    let b_core = b.split(['-', '+']).next().unwrap_or(b);
    match (parse(a), parse(b_core)) {
        // Same numbers: a release is newer than its pre-release (1.0.0 > 1.0.0-rc.1).
        (Some(x), Some(y)) => x > y || (x == y && b_core.len() < b.len()),
        _ => false,
    }
}

pub fn verify(key: &VerifyingKey, data: &[u8], der: &[u8]) -> bool {
    Signature::from_der(der).is_ok_and(|s| key.verify(data, &s).is_ok())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn read_trim(p: &Path) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Write `content` to `path` atomically (temp file + rename).
fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path)
}

impl Updater {
    /// `None` for development builds and copies not installed by the installer.
    pub fn new(exe_dir: &Path) -> Option<Updater> {
        let versions = exe_dir.parent()?;
        if versions.file_name()? != "versions" {
            return None;
        }
        let installed = exe_dir.file_name()?.to_str()?.to_string();
        if !p::local::valid_version(&installed) {
            return None;
        }
        let app = versions.parent()?.to_path_buf();
        let mut pem = env!("EASYTOOLS_RELEASE_PUBKEY").replace('|', "\n");
        let repo = env!("EASYTOOLS_RELEASE_REPO");
        let mut base = format!("https://github.com/{repo}/releases/latest/download");
        let mut interval = DAY;
        // Tests point a debug engine at a local release signed with a throwaway key.
        if cfg!(debug_assertions) {
            if let Some(b) = std::env::var_os("EASYTOOLS_UPDATE_BASE") {
                base = b.to_string_lossy().trim_end_matches('/').to_string();
            }
            if let Some(k) = std::env::var_os("EASYTOOLS_UPDATE_PUBKEY_FILE") {
                pem = std::fs::read_to_string(k).unwrap_or_default();
            }
            if let Some(s) = std::env::var("EASYTOOLS_UPDATE_INTERVAL_SECS")
                .ok()
                .and_then(|v| v.parse().ok())
            {
                interval = Duration::from_secs(s);
            }
        } else if repo.is_empty() {
            return None;
        }
        let key = VerifyingKey::from_public_key_pem(pem.trim()).ok()?;
        let last_check = read_trim(&app.join("update-check")).and_then(|s| s.parse().ok());
        Some(Updater {
            status: Mutex::new(UpdateStatus {
                state: UpdateState::UpToDate,
                installed: Some(installed.clone()),
                available: None,
                last_check,
                message: None,
            }),
            app,
            installed,
            base,
            key,
            interval,
            busy: AtomicBool::new(false),
        })
    }

    pub fn status(&self) -> UpdateStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    fn set(&self, state: UpdateState, available: Option<String>, message: Option<String>) {
        let mut s = self.status.lock().unwrap();
        s.state = state;
        if available.is_some() {
            s.available = available;
        }
        s.message = message;
    }

    pub fn due(&self) -> bool {
        let last = self.status.lock().unwrap().last_check.unwrap_or(0);
        now().saturating_sub(last) >= self.interval.as_secs()
    }

    fn bad_versions(&self) -> Vec<String> {
        std::fs::read_to_string(self.app.join("bad-versions"))
            .unwrap_or_default()
            .lines()
            .map(|l| l.trim().to_string())
            .collect()
    }

    async fn fetch_small(&self, http: &reqwest::Client, name: &str) -> Result<Vec<u8>, String> {
        let url = format!("{}/{name}", self.base);
        if cfg!(debug_assertions)
            && let Some(path) = url.strip_prefix("file://")
        {
            return std::fs::read(path).map_err(|e| format!("{name}: {e}"));
        }
        let mut res = http
            .get(&url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| format!("{name}: {}", e.without_url()))?;
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(|e| e.without_url().to_string())? {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_MANIFEST {
                return Err(format!("{name}: too large"));
            }
        }
        Ok(body)
    }

    /// Download `name` into `dest`, enforcing the signed size and SHA-256.
    async fn fetch_package(
        &self,
        http: &reqwest::Client,
        name: &str,
        size: u64,
        sha: &str,
        dest: &Path,
    ) -> Result<(), String> {
        use tokio::io::AsyncWriteExt;
        if size > MAX_PACKAGE {
            return Err("package too large".into());
        }
        let url = format!("{}/{name}", self.base);
        let mut file = tokio::fs::File::create(dest)
            .await
            .map_err(|e| e.to_string())?;
        let mut hash = Sha256::new();
        let mut got = 0u64;
        if cfg!(debug_assertions)
            && let Some(path) = url.strip_prefix("file://")
        {
            let data = std::fs::read(path).map_err(|e| e.to_string())?;
            got = data.len() as u64;
            hash.update(&data);
            file.write_all(&data).await.map_err(|e| e.to_string())?;
        } else {
            let res = http
                .get(&url)
                .send()
                .await
                .and_then(|r| r.error_for_status())
                .map_err(|e| e.without_url().to_string())?;
            let mut stream = res.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|e| e.without_url().to_string())?;
                got += chunk.len() as u64;
                if got > size {
                    return Err("package larger than announced".into());
                }
                hash.update(&chunk);
                file.write_all(&chunk).await.map_err(|e| e.to_string())?;
            }
        }
        file.sync_all().await.map_err(|e| e.to_string())?;
        if got != size {
            return Err("package size mismatch".into());
        }
        if hex::encode(hash.finalize()) != sha {
            return Err("package checksum mismatch".into());
        }
        Ok(())
    }

    /// Check for a newer release and stage it. Never touches `current`.
    pub async fn check(&self, http: &reqwest::Client) -> UpdateStatus {
        if self.busy.swap(true, Ordering::SeqCst) {
            return self.status();
        }
        self.set(UpdateState::Checking, None, None);
        let r = self.check_inner(http).await;
        match r {
            Ok(None) => self.set(UpdateState::UpToDate, None, None),
            Ok(Some(v)) => self.set(UpdateState::Ready, Some(v), None),
            Err(e) => {
                elog!("update check failed: {e}");
                self.set(UpdateState::Failed, None, Some(e));
            }
        }
        self.busy.store(false, Ordering::SeqCst);
        self.status()
    }

    async fn check_inner(&self, http: &reqwest::Client) -> Result<Option<String>, String> {
        let manifest = self.fetch_small(http, "release.txt").await?;
        let sig = self.fetch_small(http, "release.txt.sig").await?;
        if !verify(&self.key, &manifest, &sig) {
            return Err("release signature is not valid".into());
        }
        let text = String::from_utf8(manifest).map_err(|_| "manifest is not UTF-8")?;
        let rel = parse_release(&text, PLATFORM)?;
        let t = now();
        self.status.lock().unwrap().last_check = Some(t);
        let _ = write_atomic(&self.app.join("update-check"), &t.to_string());
        if !newer(&rel.version, &self.installed) || self.bad_versions().contains(&rel.version) {
            return Ok(None);
        }
        let target = self.app.join("versions").join(&rel.version);
        if target.join(format!("easytools-engine{EXE}")).is_file()
            && read_trim(&target.join("VERSION")).as_deref() == Some(&rel.version)
        {
            return Ok(Some(rel.version)); // already staged
        }
        let (name, size, sha) = rel
            .package
            .ok_or_else(|| format!("no package for {PLATFORM}"))?;
        elog!("update {} -> {}: downloading", self.installed, rel.version);
        self.set(UpdateState::Downloading, Some(rel.version.clone()), None);
        let downloads = self.app.join("downloads");
        std::fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
        let pkg = downloads.join(&name);
        let staged = async {
            self.fetch_package(http, &name, size, &sha, &pkg).await?;
            let staging = self
                .app
                .join("versions")
                .join(format!(".staging-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&staging);
            std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
            let unpacked = unpack(&pkg, &staging).and_then(|_| {
                for f in [
                    format!("easytools-engine{EXE}"),
                    format!("easytools-host{EXE}"),
                ] {
                    if !staging.join(&f).is_file() {
                        return Err(format!("package has no {f}"));
                    }
                }
                if read_trim(&staging.join("VERSION")).as_deref() != Some(&rel.version) {
                    return Err("package VERSION does not match the manifest".into());
                }
                let _ = std::fs::remove_dir_all(&target);
                std::fs::rename(&staging, &target).map_err(|e| e.to_string())
            });
            if unpacked.is_err() {
                let _ = std::fs::remove_dir_all(&staging);
            }
            unpacked
        }
        .await;
        let _ = std::fs::remove_file(&pkg);
        staged?;
        elog!("update {} staged", rel.version);
        Ok(Some(rel.version))
    }

    /// Switch to the staged version. Call only when no job is running.
    pub fn apply(&self) -> UpdateStatus {
        let st = self.status();
        let v = match (&st.state, &st.available) {
            (UpdateState::Ready, Some(v)) => v.clone(),
            _ => return st,
        };
        match self.apply_inner(&v) {
            Ok(()) => {
                elog!("update {} -> {v}: applied", self.installed);
                self.set(UpdateState::Applied, None, None);
            }
            Err(e) => {
                elog!("update apply failed: {e}");
                self.set(UpdateState::Failed, None, Some(e));
            }
        }
        self.status()
    }

    fn apply_inner(&self, v: &str) -> Result<(), String> {
        let dir = self.app.join("versions").join(v);
        let new_host = dir.join(format!("easytools-host{EXE}"));
        let bin = self.app.join("bin");
        let host = bin.join(format!("easytools-host{EXE}"));
        let io = |e: std::io::Error| e.to_string();
        // Host first: browsers launch it by this fixed path. A running host.exe cannot
        // be overwritten on Windows but can be renamed.
        let tmp = bin.join(format!(".easytools-host{EXE}.new"));
        std::fs::copy(&new_host, &tmp).map_err(io)?;
        if cfg!(windows) && host.exists() {
            let old = bin.join(format!("easytools-host.{}.old", now()));
            std::fs::rename(&host, old).map_err(io)?;
        }
        std::fs::rename(&tmp, &host).map_err(io)?;
        write_atomic(&self.app.join("previous"), &format!("{}\n", self.installed)).map_err(io)?;
        write_atomic(&self.app.join("current"), &format!("{v}\n")).map_err(io)?;
        // Keep current, previous and the running version; drop the rest.
        if let Ok(rd) = std::fs::read_dir(self.app.join("versions")) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if n != v && n != self.installed && !n.starts_with('.') {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        // New browsers and changed manifests; failures here are not fatal.
        let mut cmd = std::process::Command::new(&host);
        cmd.args(["--register", "--quiet"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let _ = cmd.status();
        Ok(())
    }

    /// Status for a client: an unsupported build answers without network access.
    pub fn unsupported() -> UpdateStatus {
        UpdateStatus {
            state: UpdateState::Unsupported,
            installed: None,
            available: None,
            last_check: None,
            message: None,
        }
    }
}

/// Unpack with the OS's own tar (bsdtar on macOS and Windows 10+ also reads zip).
fn unpack(archive: &Path, dir: &Path) -> Result<(), String> {
    let tar = if cfg!(windows) {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("System32")
            .join("tar.exe")
    } else if Path::new("/usr/bin/tar").exists() {
        PathBuf::from("/usr/bin/tar")
    } else {
        PathBuf::from("/bin/tar")
    };
    let mut cmd = std::process::Command::new(tar);
    cmd.arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    match cmd.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("unpacking failed: {s}")),
        Err(e) => Err(format!("unpacking failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("0.2.0", "0.1.9"));
        assert!(newer("1.0.0", "0.99.99"));
        assert!(newer("0.1.1", "0.1.1-rc.1"));
        assert!(!newer("0.1.1", "0.1.1"));
        assert!(!newer("0.1.0", "0.1.1"));
        assert!(
            !newer("0.2.0-rc.1", "0.1.0"),
            "pre-releases are not offered"
        );
        assert!(!newer("garbage", "0.1.0"));
    }

    #[test]
    fn manifest() {
        let sha = "a".repeat(64);
        let text = format!(
            "easytools-release 1\nversion 0.2.0\nfile linux-x64 easytools-0.2.0-linux-x64.tar.gz 10 {sha}\nfile macos-arm64 m.tar.gz 20 {sha}\nfile install.sh install.sh 5 {sha}\n"
        );
        let r = parse_release(&text, "macos-arm64").unwrap();
        assert_eq!(r.version, "0.2.0");
        assert_eq!(r.package, Some(("m.tar.gz".into(), 20, sha.clone())));
        assert_eq!(parse_release(&text, "windows-x64").unwrap().package, None);
        assert!(parse_release("easytools-release 2\nversion 1.0.0\n", "x").is_err());
        let evil = format!("easytools-release 1\nversion 0.2.0\nfile linux-x64 ../x 10 {sha}\n");
        assert!(parse_release(&evil, "linux-x64").is_err());
        assert!(parse_release("easytools-release 1\nversion ../../x\n", "x").is_err());
    }

    #[test]
    fn signature_made_by_openssl() {
        // `openssl ecparam -name prime256v1 -genkey` + `openssl dgst -sha256 -sign`, as
        // install.sh verifies it; the release script signs the same way with Node.
        let pem = "-----BEGIN PUBLIC KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAElPPXztIlG1MUNX5jVzG0RhrSAACS\nWdLaaKEbeEN/1GKlR8srLsaOmR4TtC/ffgiKhCsjBtJvnYd6nrHP06nbRg==\n-----END PUBLIC KEY-----";
        let key = VerifyingKey::from_public_key_pem(pem).unwrap();
        let msg = b"easytools-release 1\nversion 9.9.9\n";
        let sig = hex::decode("304402200c961c03d1725ab50be2dbb3348452abb17c6b5063cc46c6d68c3002056b32bb022076ca927346598f2d81af151390cf5c2a09f757d6860c83c5cf9c02fe02065422").unwrap();
        assert!(verify(&key, msg, &sig));
        assert!(!verify(&key, b"easytools-release 1\nversion 9.9.8\n", &sig));
        let mut bad = sig.clone();
        bad[10] ^= 1;
        assert!(!verify(&key, msg, &bad));
        assert!(!verify(&key, msg, b"not der"));
    }
}
