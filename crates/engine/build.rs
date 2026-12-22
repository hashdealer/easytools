//! Embed the release channel (repository and signing public key) used by the updater.
//! The same files feed the installer scripts (scripts/release/configure.mjs), so the
//! engine trusts exactly the key the installer trusted.
use std::path::Path;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = root.join("release.config.json");
    let key = root.join("installers/keys/release.pub.pem");
    println!("cargo:rerun-if-changed={}", cfg.display());
    println!("cargo:rerun-if-changed={}", key.display());
    let repo = std::fs::read_to_string(&cfg)
        .ok()
        .and_then(|s| {
            let start = s.find("\"repo\"")?;
            let rest = &s[start + 6..];
            let open = rest.find('"')? + 1;
            let close = rest[open..].find('"')? + open;
            Some(rest[open..close].to_string())
        })
        .unwrap_or_default();
    let pem = std::fs::read_to_string(&key).unwrap_or_default();
    println!("cargo:rustc-env=EASYTOOLS_RELEASE_REPO={repo}");
    // Single line for rustc-env; the updater restores the newlines.
    println!(
        "cargo:rustc-env=EASYTOOLS_RELEASE_PUBKEY={}",
        pem.trim().replace('\n', "|")
    );
}
