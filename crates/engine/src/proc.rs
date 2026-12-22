//! Child processes: shipped executables only, arguments as an array, no shell,
//! a minimal environment, and a process tree that can be stopped as a whole
//! (process group on Unix, Job Object on Windows).

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::{Child, Command};

/// Environment variables children may inherit. Everything else — notably proxy
/// variables and tool config locations — is dropped.
const ENV_KEEP: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "SystemRoot",
    "windir",
    "USERPROFILE",
    "LOCALAPPDATA",
    "APPDATA",
    "SYSTEMDRIVE",
    "XDG_RUNTIME_DIR",
];

pub struct Proc {
    pub child: Child,
    #[cfg(windows)]
    job: win::Job,
}

pub fn spawn(program: &Path, args: &[String]) -> std::io::Result<Proc> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for k in ENV_KEEP {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    cmd.env("LANG", "C.UTF-8").env("LC_ALL", "C.UTF-8");
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let child = cmd.spawn()?;
    #[cfg(windows)]
    let job = {
        let job = win::Job::new()?;
        if let Some(h) = child.raw_handle() {
            job.assign(h)?;
        }
        job
    };
    Ok(Proc {
        child,
        #[cfg(windows)]
        job,
    })
}

impl Proc {
    /// Ask the whole tree to stop, then force it after a grace period.
    pub async fn stop_tree(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            // SAFETY: plain syscalls on a process group we created.
            unsafe { libc::killpg(pid as i32, libc::SIGTERM) };
            if tokio::time::timeout(Duration::from_secs(3), self.child.wait())
                .await
                .is_err()
            {
                unsafe { libc::killpg(pid as i32, libc::SIGKILL) };
            }
        }
        #[cfg(windows)]
        {
            self.job.terminate();
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };

    pub struct Job(HANDLE);
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn new() -> std::io::Result<Job> {
            // SAFETY: Win32 calls with valid pointers to locals.
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if h.is_null() {
                    return Err(std::io::Error::last_os_error());
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) == 0
                {
                    CloseHandle(h);
                    return Err(std::io::Error::last_os_error());
                }
                Ok(Job(h))
            }
        }

        pub fn assign(&self, process: *mut c_void) -> std::io::Result<()> {
            // SAFETY: both handles are valid for the duration of the call.
            if unsafe { AssignProcessToJobObject(self.0, process as HANDLE) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn terminate(&self) {
            // SAFETY: valid job handle.
            unsafe { TerminateJobObject(self.0, 1) };
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // KILL_ON_JOB_CLOSE: closing the last handle ends every process in the job.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// Open the system file manager with the file selected. Fixed system programs only.
pub fn reveal(path: &Path) -> std::io::Result<()> {
    let mut cmd;
    #[cfg(target_os = "macos")]
    {
        cmd = std::process::Command::new("/usr/bin/open");
        cmd.arg("-R").arg(path);
    }
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        cmd = std::process::Command::new(std::path::PathBuf::from(root).join("explorer.exe"));
        let mut arg = std::ffi::OsString::from("/select,");
        arg.push(path.as_os_str());
        cmd.arg(arg);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        cmd = std::process::Command::new("/usr/bin/xdg-open");
        cmd.arg(path.parent().unwrap_or(path));
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}
