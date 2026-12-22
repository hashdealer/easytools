//! Native Messaging registration for every supported browser of the current user.
//!
//! Used by the installers (`easytools-host --register` / `--unregister`) and by the engine
//! on start, so a browser installed after EasyTools is picked up without a new command.
//! Writes only per-user locations; never needs administrator rights.

use std::path::{Path, PathBuf};

use easytools_protocol::local;

use crate::ids;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Chromium,
    Firefox,
}

struct Target {
    label: &'static str,
    kind: Kind,
    /// Unix: directory holding `<name>.json`. Windows: registry key (under HKCU) whose
    /// default value points at the manifest file.
    location: String,
    /// Unix: register only when this browser folder exists (the browser is installed).
    #[cfg_attr(windows, allow(dead_code))]
    browser_dir: Option<PathBuf>,
}

pub fn host_name() -> &'static str {
    if cfg!(debug_assertions) {
        local::HOST_NAME_DEV
    } else {
        local::HOST_NAME_RELEASE
    }
}

fn manifest(kind: Kind, host_path: &Path) -> String {
    let mut m = serde_json::json!({
        "name": host_name(),
        "description": "EasyTools Engine",
        "path": host_path.to_string_lossy(),
        "type": "stdio",
    });
    match kind {
        Kind::Chromium => {
            let origins: Vec<String> = ids::chromium_ids()
                .into_iter()
                .map(|id| format!("chrome-extension://{id}/"))
                .collect();
            m["allowed_origins"] = origins.into();
        }
        Kind::Firefox => m["allowed_extensions"] = ids::gecko_ids().into(),
    }
    serde_json::to_string_pretty(&m).unwrap() + "\n"
}

#[cfg(target_os = "macos")]
fn targets() -> Vec<Target> {
    let Some(home) = dirs::home_dir() else {
        return vec![];
    };
    let base = home.join("Library/Application Support");
    let mut t: Vec<Target> = [
        ("Google Chrome", "Google/Chrome"),
        ("Google Chrome Beta", "Google/Chrome Beta"),
        ("Google Chrome for Testing", "Google/Chrome for Testing"),
        ("Chromium", "Chromium"),
        ("Microsoft Edge", "Microsoft Edge"),
        ("Brave", "BraveSoftware/Brave-Browser"),
        ("Vivaldi", "Vivaldi"),
        ("Yandex Browser", "Yandex/YandexBrowser"),
    ]
    .into_iter()
    .map(|(label, sub)| Target {
        label,
        kind: Kind::Chromium,
        location: base
            .join(sub)
            .join("NativeMessagingHosts")
            .to_string_lossy()
            .into(),
        browser_dir: Some(base.join(sub)),
    })
    .collect();
    t.push(Target {
        label: "Firefox",
        kind: Kind::Firefox,
        location: base
            .join("Mozilla/NativeMessagingHosts")
            .to_string_lossy()
            .into(),
        browser_dir: Some(base.join("Firefox")),
    });
    t
}

#[cfg(all(unix, not(target_os = "macos")))]
fn targets() -> Vec<Target> {
    let Some(home) = dirs::home_dir() else {
        return vec![];
    };
    let cfg = dirs::config_dir().unwrap_or_else(|| home.join(".config"));
    let mut t: Vec<Target> = [
        ("Google Chrome", "google-chrome"),
        ("Google Chrome Beta", "google-chrome-beta"),
        ("Chromium", "chromium"),
        ("Microsoft Edge", "microsoft-edge"),
        ("Brave", "BraveSoftware/Brave-Browser"),
        ("Vivaldi", "vivaldi"),
        ("Yandex Browser", "yandex-browser"),
    ]
    .into_iter()
    .map(|(label, sub)| Target {
        label,
        kind: Kind::Chromium,
        location: cfg
            .join(sub)
            .join("NativeMessagingHosts")
            .to_string_lossy()
            .into(),
        browser_dir: Some(cfg.join(sub)),
    })
    .collect();
    t.push(Target {
        label: "Firefox",
        kind: Kind::Firefox,
        location: home
            .join(".mozilla/native-messaging-hosts")
            .to_string_lossy()
            .into(),
        browser_dir: Some(home.join(".mozilla")),
    });
    t
}

#[cfg(windows)]
fn targets() -> Vec<Target> {
    // Chrome's key is also read by Vivaldi, Opera and Opera GX.
    [
        (
            "Google Chrome, Vivaldi, Opera",
            Kind::Chromium,
            r"Software\Google\Chrome",
        ),
        ("Chromium", Kind::Chromium, r"Software\Chromium"),
        ("Microsoft Edge", Kind::Chromium, r"Software\Microsoft\Edge"),
        (
            "Brave",
            Kind::Chromium,
            r"Software\BraveSoftware\Brave-Browser",
        ),
        (
            "Yandex Browser",
            Kind::Chromium,
            r"Software\Yandex\YandexBrowser",
        ),
        ("Firefox", Kind::Firefox, r"Software\Mozilla"),
    ]
    .into_iter()
    .map(|(label, kind, key)| Target {
        label,
        kind,
        location: format!(r"{key}\NativeMessagingHosts\{}", host_name()),
        browser_dir: None,
    })
    .collect()
}

/// Write the manifest only when it differs, so repeated runs are cheap and quiet.
fn write_if_changed(path: &Path, content: &str) -> std::io::Result<bool> {
    if std::fs::read_to_string(path).is_ok_and(|c| c == content) {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path)?;
    Ok(true)
}

pub struct Outcome {
    pub registered: Vec<&'static str>,
    pub changed: bool,
}

/// Register `host_path` for every installed browser. Returns the browsers covered.
pub fn register(host_path: &Path) -> std::io::Result<Outcome> {
    let mut out = Outcome {
        registered: vec![],
        changed: false,
    };
    #[cfg(windows)]
    let manifests = local::app_dir().join("manifests");
    for t in targets() {
        #[cfg(unix)]
        {
            if t.browser_dir.as_ref().is_some_and(|d| !d.is_dir()) {
                continue;
            }
            let file = Path::new(&t.location).join(format!("{}.json", host_name()));
            out.changed |= write_if_changed(&file, &manifest(t.kind, host_path))?;
        }
        #[cfg(windows)]
        {
            let suffix = if t.kind == Kind::Chromium {
                "chromium"
            } else {
                "firefox"
            };
            let file = manifests.join(format!("{}.{suffix}.json", host_name()));
            out.changed |= write_if_changed(&file, &manifest(t.kind, host_path))?;
            out.changed |= reg::set_default(&t.location, &file.to_string_lossy())?;
        }
        out.registered.push(t.label);
    }
    Ok(out)
}

/// Remove every registration this build could have written (installed browsers or not).
pub fn unregister() -> std::io::Result<Vec<&'static str>> {
    let mut removed = vec![];
    for t in targets() {
        #[cfg(unix)]
        {
            let file = Path::new(&t.location).join(format!("{}.json", host_name()));
            if file.exists() {
                std::fs::remove_file(&file)?;
                removed.push(t.label);
            }
        }
        #[cfg(windows)]
        if reg::delete(&t.location)? {
            removed.push(t.label);
        }
    }
    #[cfg(windows)]
    let _ = std::fs::remove_dir_all(local::app_dir().join("manifests"));
    Ok(removed)
}

#[cfg(windows)]
mod reg {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
        RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn err(code: u32) -> std::io::Error {
        std::io::Error::from_raw_os_error(code as i32)
    }

    fn current(key: &str) -> Option<String> {
        // SAFETY: plain registry calls with owned, NUL-terminated buffers.
        unsafe {
            let mut h: HKEY = std::ptr::null_mut();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide(key).as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut h,
            ) != ERROR_SUCCESS
            {
                return None;
            }
            let mut buf = vec![0u16; 1024];
            let mut len = (buf.len() * 2) as u32;
            let mut ty = 0u32;
            let rc = RegQueryValueExW(
                h,
                std::ptr::null(),
                std::ptr::null(),
                &mut ty,
                buf.as_mut_ptr().cast(),
                &mut len,
            );
            RegCloseKey(h);
            if rc != ERROR_SUCCESS || ty != REG_SZ {
                return None;
            }
            let n = (len as usize / 2).min(buf.len());
            Some(
                String::from_utf16_lossy(&buf[..n])
                    .trim_end_matches('\0')
                    .to_string(),
            )
        }
    }

    /// Set the key's default value. Returns whether anything changed.
    pub fn set_default(key: &str, value: &str) -> std::io::Result<bool> {
        if current(key).as_deref() == Some(value) {
            return Ok(false);
        }
        // SAFETY: as above.
        unsafe {
            let mut h: HKEY = std::ptr::null_mut();
            let rc = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wide(key).as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut h,
                std::ptr::null_mut(),
            );
            if rc != ERROR_SUCCESS {
                return Err(err(rc));
            }
            let data = wide(value);
            let rc = RegSetValueExW(
                h,
                std::ptr::null(),
                0,
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            );
            RegCloseKey(h);
            if rc != ERROR_SUCCESS {
                return Err(err(rc));
            }
        }
        Ok(true)
    }

    pub fn delete(key: &str) -> std::io::Result<bool> {
        // SAFETY: as above.
        let rc = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(key).as_ptr()) };
        match rc {
            ERROR_SUCCESS => Ok(true),
            ERROR_FILE_NOT_FOUND => Ok(false),
            rc => Err(err(rc)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_lists_only_allowed_callers() {
        let c: serde_json::Value =
            serde_json::from_str(&manifest(Kind::Chromium, Path::new("/x/easytools-host")))
                .unwrap();
        assert_eq!(c["name"], host_name());
        assert_eq!(c["path"], "/x/easytools-host");
        assert!(c.get("allowed_extensions").is_none());
        for o in c["allowed_origins"].as_array().unwrap() {
            let id = o
                .as_str()
                .unwrap()
                .trim_start_matches("chrome-extension://")
                .trim_end_matches('/');
            assert!(ids::chromium_allowed(id));
        }
        let f: serde_json::Value =
            serde_json::from_str(&manifest(Kind::Firefox, Path::new("/x/h"))).unwrap();
        for e in f["allowed_extensions"].as_array().unwrap() {
            assert!(ids::gecko_allowed(e.as_str().unwrap()));
        }
    }
}
