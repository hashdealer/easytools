//! EasyTools Native Messaging host.
//!
//! Launched by the browser per connection. Verifies the calling extension, connects to
//! the per-user engine (starting it as a detached process when absent), introduces the
//! browser with `_attach`, then relays frames in both directions. stdout carries only
//! Native Messaging frames; diagnostics go to stderr.

mod ids;
mod register;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use easytools_protocol::{self as p, BrowserFamily, ErrorBody, ErrorCode, Response};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Who launched us, from the arguments the browser passes.
/// Chromium: `chrome-extension://<id>/` (+ `--parent-window=N` on Windows).
/// Firefox: `<path to host manifest> <extension id>`.
fn identify(args: &[String]) -> Option<(BrowserFamily, String)> {
    if let Some(origin) = args.iter().find(|a| a.starts_with("chrome-extension://")) {
        let id = origin
            .trim_start_matches("chrome-extension://")
            .trim_end_matches('/');
        return ids::chromium_allowed(id).then(|| (BrowserFamily::Chromium, origin.clone()));
    }
    if args.len() >= 3 {
        let id = &args[2];
        return ids::gecko_allowed(id).then(|| (BrowserFamily::Firefox, id.clone()));
    }
    None
}

async fn read_frame<R: AsyncRead + Unpin>(
    r: &mut R,
    limit: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let n = u32::from_le_bytes(len) as usize;
    if n > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("frame of {n} bytes exceeds {limit}"),
        ));
    }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf).await?;
    Ok(Some(buf))
}

async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, payload: &[u8]) -> std::io::Result<()> {
    w.write_all(&p::frame::encode(payload)).await?;
    w.flush().await
}

async fn reply_error(id: &str, code: ErrorCode, msg: &str) {
    let resp = Response::err(id, ErrorBody::new(code, msg));
    let mut out = tokio::io::stdout();
    let _ = write_frame(&mut out, &serde_json::to_vec(&resp).unwrap()).await;
}

const EXE: &str = if cfg!(windows) { ".exe" } else { "" };

/// Installed layout: `<app>/bin/easytools-host` starts `<app>/versions/<current>/easytools-engine`,
/// so an update only has to switch `<app>/current`. Development builds use the sibling binary.
fn app_dir() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    if dir.file_name()? != "bin" {
        return None;
    }
    let app = dir.parent()?.to_path_buf();
    app.join("current").is_file().then_some(app)
}

fn read_version(app: &std::path::Path, file: &str) -> Option<String> {
    let v = std::fs::read_to_string(app.join(file)).ok()?;
    let v = v.trim().to_string();
    p::local::valid_version(&v).then_some(v)
}

fn engine_in(app: &std::path::Path, version: &str) -> Option<PathBuf> {
    let e = app
        .join("versions")
        .join(version)
        .join(format!("easytools-engine{EXE}"));
    e.is_file().then_some(e)
}

fn engine_path() -> Option<PathBuf> {
    if let Some(app) = app_dir()
        && let Some(e) = read_version(&app, "current").and_then(|v| engine_in(&app, &v))
    {
        return Some(e);
    }
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let p = dir.join(format!("easytools-engine{EXE}"));
    p.is_file().then_some(p)
}

/// The current version does not start: go back to the previous one and remember the
/// failed version so the updater does not install it again.
fn roll_back() -> Option<PathBuf> {
    let app = app_dir()?;
    let current = read_version(&app, "current")?;
    let previous = read_version(&app, "previous").filter(|p| *p != current)?;
    let engine = engine_in(&app, &previous)?;
    eprintln!("easytools-host: engine {current} does not start; rolling back to {previous}");
    use std::io::Write;
    let mut bad = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(app.join("bad-versions"))
        .ok()?;
    let _ = writeln!(bad, "{current}");
    let tmp = app.join("current.rollback");
    std::fs::write(&tmp, format!("{previous}\n")).ok()?;
    std::fs::rename(&tmp, app.join("current")).ok()?;
    let _ = std::fs::remove_file(app.join("previous"));
    Some(engine)
}

/// Start the engine so that it survives this host, the browser port and the browser.
fn spawn_engine(exe: &std::path::Path) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(exe);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // New session: no controlling terminal, not in the browser's process group.
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        cmd.spawn().map(|_| ())
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        // Browsers put native hosts in a Job Object that is killed on browser exit.
        // Breaking away keeps the engine alive; if the job forbids it, start inside the
        // job and report it (see STATUS.md: Windows lifecycle to be verified).
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        match cmd.spawn() {
            Ok(_) => Ok(()),
            Err(e) => {
                eprintln!(
                    "easytools-host: breakaway from job refused ({e}); engine may stop with the browser"
                );
                cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
                cmd.spawn().map(|_| ())
            }
        }
    }
}

#[cfg(unix)]
type EngineStream = tokio::net::UnixStream;
#[cfg(windows)]
type EngineStream = tokio::net::windows::named_pipe::NamedPipeClient;

async fn try_connect() -> std::io::Result<EngineStream> {
    #[cfg(unix)]
    {
        tokio::net::UnixStream::connect(p::local::socket_path()).await
    }
    #[cfg(windows)]
    {
        tokio::net::windows::named_pipe::ClientOptions::new().open(p::local::pipe_name())
    }
}

async fn wait_for_engine(timeout: Duration) -> std::io::Result<EngineStream> {
    let deadline = Instant::now() + timeout;
    loop {
        match try_connect().await {
            Ok(s) => return Ok(s),
            Err(e) if Instant::now() > deadline => return Err(e),
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

async fn connect() -> std::io::Result<EngineStream> {
    if let Ok(s) = try_connect().await {
        return Ok(s);
    }
    let exe = engine_path().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "engine binary missing")
    })?;
    let first = match spawn_engine(&exe) {
        Ok(()) => wait_for_engine(Duration::from_secs(10)).await,
        Err(e) => Err(e),
    };
    match first {
        Ok(s) => Ok(s),
        Err(e) => {
            // Another engine may have won the start race meanwhile.
            if let Ok(s) = try_connect().await {
                return Ok(s);
            }
            let Some(previous) = roll_back() else {
                return Err(e);
            };
            spawn_engine(&previous)?;
            wait_for_engine(Duration::from_secs(10)).await
        }
    }
}

/// Installer commands. Browsers never pass these: Chromium passes an origin, Firefox a
/// manifest path and an add-on ID.
async fn command(args: &[String]) -> Option<i32> {
    match args.get(1).map(String::as_str) {
        Some("--register") => {
            let quiet = args.iter().any(|a| a == "--quiet");
            let exe = match std::env::current_exe() {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("easytools-host: {e}");
                    return Some(1);
                }
            };
            match register::register(&exe) {
                Ok(o) => {
                    if !quiet {
                        for b in &o.registered {
                            println!("registered\t{b}");
                        }
                    }
                    Some(0)
                }
                Err(e) => {
                    eprintln!("easytools-host: registration failed: {e}");
                    Some(1)
                }
            }
        }
        Some("--unregister") => match register::unregister() {
            Ok(removed) => {
                for b in removed {
                    println!("removed\t{b}");
                }
                Some(0)
            }
            Err(e) => {
                eprintln!("easytools-host: {e}");
                Some(1)
            }
        },
        Some("--self-test") => Some(self_test().await),
        _ => None,
    }
}

/// Start (or reach) the engine exactly as a browser would and ask for its versions.
/// Prints `ok\t<engine version>\t<protocol>` on success.
async fn self_test() -> i32 {
    let fail = |what: &str| {
        eprintln!("easytools-host: self-test failed: {what}");
        1
    };
    let stream = match connect().await {
        Ok(s) => s,
        Err(e) => return fail(&format!("engine not reachable: {e}")),
    };
    let (mut rd, mut wr) = tokio::io::split(stream);
    let msgs = [
        serde_json::json!({"v": p::PROTOCOL_VERSION, "id": "_attach", "op": "_attach",
            "data": {"browser": "chromium", "extensionId": "installer-self-test", "hostVersion": env!("CARGO_PKG_VERSION")}}),
        serde_json::json!({"v": p::PROTOCOL_VERSION, "id": "t1", "op": "hello",
            "data": {"protocol": p::PROTOCOL_VERSION, "extensionVersion": "installer"}}),
    ];
    let mut hello = None;
    for m in msgs {
        if write_frame(&mut wr, m.to_string().as_bytes())
            .await
            .is_err()
        {
            return fail("engine closed the connection");
        }
        let reply = tokio::time::timeout(
            Duration::from_secs(10),
            read_frame(&mut rd, p::MAX_RESPONSE_BYTES),
        )
        .await;
        let Ok(Ok(Some(frame))) = reply else {
            return fail("no answer from engine");
        };
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&frame) else {
            return fail("malformed answer");
        };
        if v["ok"] != true {
            return fail(&format!("engine refused: {}", v["error"]));
        }
        hello = Some(v);
    }
    let data = &hello.unwrap()["data"];
    println!(
        "ok\t{}\t{}",
        data["engineVersion"].as_str().unwrap_or("?"),
        data["protocol"]
    );
    0
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version") {
        println!(
            "easytools-host {} protocol {}",
            env!("CARGO_PKG_VERSION"),
            p::PROTOCOL_VERSION
        );
        return;
    }
    if let Some(code) = command(&args).await {
        std::process::exit(code);
    }
    let Some((browser, extension_id)) = identify(&args) else {
        eprintln!("easytools-host: caller is not an allowed extension");
        reply_error(
            "_host",
            ErrorCode::Forbidden,
            "caller is not an allowed EasyTools extension",
        )
        .await;
        std::process::exit(1);
    };
    let stream = match connect().await {
        Ok(s) => s,
        Err(e) => {
            eprintln!("easytools-host: cannot reach engine: {e}");
            reply_error(
                "_host",
                ErrorCode::EngineMissing,
                "engine could not be started",
            )
            .await;
            std::process::exit(1);
        }
    };
    let (mut erd, mut ewr) = tokio::io::split(stream);
    let attach = serde_json::json!({
        "v": p::PROTOCOL_VERSION, "id": "_attach", "op": "_attach",
        "data": { "browser": browser, "extensionId": extension_id, "hostVersion": env!("CARGO_PKG_VERSION") }
    });
    if write_frame(&mut ewr, attach.to_string().as_bytes())
        .await
        .is_err()
    {
        std::process::exit(1);
    }
    // The engine answers the attach before anything else on this connection.
    match read_frame(&mut erd, p::MAX_RESPONSE_BYTES).await {
        Ok(Some(f))
            if serde_json::from_slice::<Response>(&f)
                .map(|r| r.ok)
                .unwrap_or(false) => {}
        _ => {
            reply_error(
                "_host",
                ErrorCode::EngineMissing,
                "engine refused the connection",
            )
            .await;
            std::process::exit(1);
        }
    }

    // Exactly one writer owns stdout so frames can never interleave.
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(256);
    let writer = async move {
        let mut stdout = tokio::io::stdout();
        while let Some(frame) = out_rx.recv().await {
            if write_frame(&mut stdout, &frame).await.is_err() {
                return;
            }
        }
    };
    let err_tx = out_tx.clone();
    let refuse = move |id: String, code: ErrorCode, msg: &'static str| {
        let tx = err_tx.clone();
        async move {
            let _ = tx
                .send(serde_json::to_vec(&Response::err(id, ErrorBody::new(code, msg))).unwrap())
                .await;
        }
    };
    let to_engine = async move {
        let mut stdin = tokio::io::stdin();
        loop {
            let frame = match read_frame(&mut stdin, p::MAX_REQUEST_BYTES).await {
                Ok(Some(f)) => f,
                Ok(None) => return, // browser closed the port
                Err(e) => {
                    eprintln!("easytools-host: bad frame from browser: {e}");
                    refuse(
                        "_host".into(),
                        ErrorCode::PayloadTooLarge,
                        "message too large",
                    )
                    .await;
                    return;
                }
            };
            // Host-internal ops are never accepted from the browser side.
            let msg = serde_json::from_slice::<serde_json::Value>(&frame).ok();
            let field = |k: &str| {
                msg.as_ref()
                    .and_then(|v| v.get(k))
                    .and_then(|o| o.as_str())
                    .map(str::to_owned)
            };
            if field("op").is_some_and(|o| o.starts_with('_')) {
                let id = field("id")
                    .filter(|i| !i.is_empty() && i.len() <= 64)
                    .unwrap_or_else(|| "_host".into());
                refuse(id, ErrorCode::Forbidden, "internal operation").await;
                continue;
            }
            if write_frame(&mut ewr, &frame).await.is_err() {
                return;
            }
        }
    };
    let to_browser = async move {
        while let Ok(Some(frame)) = read_frame(&mut erd, p::MAX_RESPONSE_BYTES).await {
            if out_tx.send(frame).await.is_err() {
                return;
            }
        }
    };
    let writer = tokio::spawn(writer);
    // Whichever side closes first ends this host; the engine keeps running.
    tokio::select! {
        _ = to_engine => {}
        _ = to_browser => {}
    }
    // Both senders are dropped now; let the writer flush what is queued.
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
}
