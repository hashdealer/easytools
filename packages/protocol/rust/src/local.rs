//! Where the per-user engine lives. Shared by host and engine so they always agree.
//!
//! * macOS: `~/Library/Application Support/EasyTools`
//! * Linux: `$XDG_DATA_HOME/easytools` (socket in `$XDG_RUNTIME_DIR/easytools` when set)
//! * Windows: `%LOCALAPPDATA%\EasyTools`, pipe `\\.\pipe\EasyTools.Engine.<user SID>`
//!
//! Debug builds honour `EASYTOOLS_DATA_DIR` so tests can run isolated engines.
//! Release builds ignore it.

use std::path::PathBuf;

pub const HOST_NAME_RELEASE: &str = "app.easytools.engine";
pub const HOST_NAME_DEV: &str = "app.easytools.engine_dev";

pub fn data_dir() -> PathBuf {
    if cfg!(debug_assertions)
        && let Some(d) = std::env::var_os("EASYTOOLS_DATA_DIR")
    {
        return PathBuf::from(d);
    }
    let base = if cfg!(target_os = "macos") || cfg!(windows) {
        dirs::data_local_dir()
    } else {
        dirs::data_dir()
    }
    .unwrap_or_else(std::env::temp_dir);
    base.join(if cfg!(any(target_os = "macos", windows)) {
        "EasyTools"
    } else {
        "easytools"
    })
}

/// Directory for the socket (Unix). Created 0700 by the engine.
#[cfg(unix)]
pub fn runtime_dir() -> PathBuf {
    if cfg!(debug_assertions) && std::env::var_os("EASYTOOLS_DATA_DIR").is_some() {
        return short_enough(data_dir().join("run"));
    }
    if cfg!(target_os = "linux")
        && let Some(r) = std::env::var_os("XDG_RUNTIME_DIR")
    {
        return short_enough(PathBuf::from(r).join("easytools"));
    }
    short_enough(data_dir().join("run"))
}

/// sun_path is 104 bytes on macOS, 108 on Linux. Fall back to a per-user temp
/// directory when the preferred location is too long.
#[cfg(unix)]
fn short_enough(dir: PathBuf) -> PathBuf {
    if dir.join("engine.sock").as_os_str().len() < 100 {
        return dir;
    }
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc_getuid() };
    PathBuf::from(format!("/tmp/easytools-{uid}"))
}

#[cfg(unix)]
unsafe extern "C" {
    #[link_name = "getuid"]
    fn libc_getuid() -> u32;
}

#[cfg(unix)]
pub fn socket_path() -> PathBuf {
    runtime_dir().join("engine.sock")
}

/// Installed program files: `<data>/app/{bin/easytools-host, current, versions/<v>/…}`.
/// `current` holds the active version; the host and the updater switch it atomically.
pub fn app_dir() -> PathBuf {
    data_dir().join("app")
}

/// A version string safe to use as a directory name (`1.2.3`, `1.2.3-rc.1`).
pub fn valid_version(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && v.as_bytes()[0].is_ascii_digit()
        && !v.contains("..")
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'+')
}

pub fn lock_path() -> PathBuf {
    data_dir().join("engine.lock")
}

pub fn log_path() -> PathBuf {
    data_dir().join("logs").join("engine.log")
}

/// `\\.\pipe\EasyTools.Engine.<SID>` — one pipe per OS user.
#[cfg(windows)]
pub fn pipe_name() -> String {
    let sid = win::current_user_sid().unwrap_or_else(|| "unknown".into());
    // Isolated test engines get their own pipe.
    if cfg!(debug_assertions)
        && let Some(d) = std::env::var_os("EASYTOOLS_DATA_DIR")
    {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in d.to_string_lossy().bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
        return format!(r"\\.\pipe\EasyTools.Engine.{sid}.{h:016x}");
    }
    format!(r"\\.\pipe\EasyTools.Engine.{sid}")
}

#[cfg(windows)]
pub mod win {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// String SID of the user running this process, e.g. `S-1-5-21-…`.
    pub fn current_user_sid() -> Option<String> {
        // SAFETY: standard token query; buffers are sized by the first call.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let mut len = 0u32;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
            let mut buf = vec![0u8; len as usize];
            let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len);
            CloseHandle(token);
            if ok == 0 {
                return None;
            }
            let tu = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut s: *mut u16 = std::ptr::null_mut();
            if ConvertSidToStringSidW(tu.User.Sid, &mut s) == 0 {
                return None;
            }
            let mut n = 0;
            while *s.add(n) != 0 {
                n += 1;
            }
            let out = String::from_utf16_lossy(std::slice::from_raw_parts(s, n));
            LocalFree(s.cast());
            Some(out)
        }
    }
}
