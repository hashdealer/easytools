//! EasyTools Engine. Started on demand by the Native Messaging host, outlives the
//! browser while jobs run, and exits 30 s after the last job/request.

// No console window on Windows: the engine is never interactive (diagnostics go to the log).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod db;
mod download;
mod engine;
mod ipc;
mod log;
mod names;
mod netguard;
mod probe;
mod proc;
mod publish;
mod update;

use std::sync::Arc;
use std::time::Duration;

use easytools_protocol::local;

pub const USER_AGENT: &str = concat!("EasyTools/", env!("CARGO_PKG_VERSION"));

fn main() {
    if std::env::args().any(|a| a == "--version") {
        println!(
            "easytools-engine {} protocol {}",
            env!("CARGO_PKG_VERSION"),
            easytools_protocol::PROTOCOL_VERSION
        );
        return;
    }
    let data = local::data_dir();
    if let Err(e) = std::fs::create_dir_all(&data) {
        eprintln!("cannot create data dir: {e}");
        std::process::exit(2);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700));
    }
    log::init(&local::log_path());

    // One engine per OS user.
    let lock = match std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(local::lock_path())
    {
        Ok(f) => f,
        Err(e) => {
            elog!("cannot open lock file: {e}");
            std::process::exit(2);
        }
    };
    if lock.try_lock().is_err() {
        elog!("another engine is already running; exiting");
        return;
    }
    {
        use std::io::{Seek, Write};
        let mut l = &lock;
        let _ = l.set_len(0);
        let _ = l.seek(std::io::SeekFrom::Start(0));
        let _ = write!(l, "{}", std::process::id());
    }

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_default();
    refresh_registration(&exe_dir);
    let mut idle = Duration::from_secs(30);
    if cfg!(debug_assertions)
        && let Some(s) = std::env::var("EASYTOOLS_IDLE_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
    {
        idle = Duration::from_secs(s);
    }
    let db = match db::Db::open(&data.join("easytools.sqlite")) {
        Ok(d) => d,
        Err(e) => {
            elog!("cannot open database: {e}");
            std::process::exit(2);
        }
    };
    elog!(
        "engine {} starting (pid {}, idle {:?})",
        env!("CARGO_PKG_VERSION"),
        std::process::id(),
        idle
    );
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .build()
        .expect("runtime");
    rt.block_on(run(engine::Engine::new(db, exe_dir, idle)));
    drop(lock);
    elog!("engine stopped");
}

/// Installed layout (`<app>/versions/<v>/easytools-engine`): re-run the host's browser
/// registration so browsers installed after EasyTools work without a new command.
/// Cheap and silent when nothing changed.
fn refresh_registration(exe_dir: &std::path::Path) {
    let Some(app) = exe_dir.parent().and_then(|v| v.parent()) else {
        return;
    };
    if exe_dir.parent().and_then(|v| v.file_name()) != Some(std::ffi::OsStr::new("versions")) {
        return;
    }
    let host = app.join("bin").join(if cfg!(windows) {
        "easytools-host.exe"
    } else {
        "easytools-host"
    });
    if !host.is_file() {
        return;
    }
    let mut cmd = std::process::Command::new(host);
    cmd.args(["--register", "--quiet"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    std::thread::spawn(move || match cmd.status() {
        Ok(s) if s.success() => {}
        Ok(s) => elog!("browser registration refresh failed: {s}"),
        Err(e) => elog!("browser registration refresh failed: {e}"),
    });
}

async fn run(engine: Arc<engine::Engine>) {
    engine.recover();
    tokio::spawn(engine.clone().scheduler());
    tokio::spawn(engine.clone().emitter());
    let listener = tokio::spawn(ipc::listen(engine.clone()));
    if let Some(u) = engine.updater.clone() {
        tokio::spawn(update_loop(engine.clone(), u));
    }

    let reason = loop {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(1)) => {
                if engine.is_idle() { break "idle"; }
                if listener.is_finished() { break "listener"; }
            }
            _ = shutdown_signal() => break "shutdown",
        }
    };
    elog!("stopping: {reason}");
    engine.broadcast_stopping(reason);
    tokio::time::sleep(Duration::from_millis(100)).await;
    engine.stop_all_for_shutdown();
    for _ in 0..100 {
        if engine.running_count() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await; // let the emitter flush final states
    engine.shutdown.cancel();
    if let Ok(Err(e)) = listener.await {
        elog!("listener error: {e}")
    }
}

/// Daily check while EasyTools is in use (the engine only runs on demand), and the
/// switch to a staged version once no job is running.
async fn update_loop(engine: Arc<engine::Engine>, u: Arc<update::Updater>) {
    // Let the request that started the engine go first.
    tokio::time::sleep(Duration::from_secs(if cfg!(debug_assertions) {
        1
    } else {
        10
    }))
    .await;
    loop {
        if u.due() {
            u.check(&engine.http).await;
        }
        if u.status().state == easytools_protocol::UpdateState::Ready && engine.no_active_jobs() {
            u.apply();
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(60)) => {}
            _ = engine.shutdown.cancelled() => return,
        }
    }
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("signal");
        tokio::select! {
            _ = term.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }
    #[cfg(windows)]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
