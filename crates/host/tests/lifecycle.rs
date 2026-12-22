//! Stage 1 end-to-end scenarios with the real host, engine, aria2c and the test stand.
//!
//! A "browser" is simulated by launching `easytools-host` exactly as browsers do:
//! Chromium passes `chrome-extension://<id>/`, Firefox passes `<manifest> <gecko id>`,
//! and messages are Native Messaging frames on stdin/stdout. Killing the host process
//! is what happens to it when the browser closes.
//!
//! Unix only for now (SIGKILL, process groups, sockets); the Windows port is pending.
#![cfg(unix)]

use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use easytools_stand::{Stand, content_sha256};
use serde_json::{Value, json};

const CHROME_ORIGIN: &str = "chrome-extension://clhbfjjfgmmaalichhjoflkjhddpibdc/";
const GECKO_ID: &str = "easytools-dev@easytools.app";
const MIB: u64 = 1024 * 1024;

struct Env {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    downloads: PathBuf,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::Builder::new()
            .prefix("et")
            .tempdir_in("/tmp")
            .unwrap();
        let data = tmp.path().join("data");
        // Cyrillic and spaces in the target path on purpose.
        let downloads = tmp.path().join("Мои загрузки");
        std::fs::create_dir_all(&data).unwrap();
        if let Some(keep) = std::env::var_os("EASYTOOLS_TEST_KEEP_LOGS") {
            // Point a symlink at the engine log for post-mortem reading.
            let _ = std::fs::create_dir_all(&keep);
            let link = PathBuf::from(keep).join(format!(
                "{}.log",
                tmp.path().file_name().unwrap().to_string_lossy()
            ));
            let _ = std::os::unix::fs::symlink(data.join("logs/engine.log"), link);
        }
        Env {
            _tmp: tmp,
            data,
            downloads,
        }
    }

    fn engine_pid(&self) -> Option<i32> {
        std::fs::read_to_string(self.data.join("engine.lock"))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    fn engine_alive(&self) -> bool {
        // SAFETY: signal 0 only checks existence.
        self.engine_pid()
            .is_some_and(|pid| unsafe { libc_kill(pid, 0) } == 0)
    }

    fn wait_engine_exit(&self, within: Duration) -> bool {
        let t = Instant::now();
        while t.elapsed() < within {
            if !self.engine_alive() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    fn kill_engine_hard(&self) {
        if let Some(pid) = self.engine_pid() {
            unsafe { libc_kill(pid, 9) };
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        if self.engine_alive() {
            if let Some(pid) = self.engine_pid() {
                unsafe { libc_kill(pid, 15) };
            }
            self.wait_engine_exit(Duration::from_secs(10));
        }
    }
}

unsafe extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}

struct Browser {
    child: Child,
    rx: mpsc::Receiver<Value>,
    pending_events: Vec<Value>,
    next: u32,
}

fn host_bin() -> PathBuf {
    let host = PathBuf::from(env!("CARGO_BIN_EXE_easytools-host"));
    let engine = host.with_file_name("easytools-engine");
    assert!(
        engine.is_file(),
        "build the engine first: cargo build -p easytools-engine"
    );
    host
}

impl Browser {
    fn launch(env: &Env, args: &[&str]) -> Browser {
        let mut child = Command::new(host_bin())
            .args(args)
            .env("EASYTOOLS_DATA_DIR", &env.data)
            .env("EASYTOOLS_DOWNLOAD_DIR", &env.downloads)
            .env("EASYTOOLS_TEST_ALLOW_LOOPBACK", "1")
            .env("EASYTOOLS_IDLE_SECS", "3")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            loop {
                let mut len = [0u8; 4];
                if out.read_exact(&mut len).is_err() {
                    return;
                }
                let mut buf = vec![0u8; u32::from_le_bytes(len) as usize];
                if out.read_exact(&mut buf).is_err() {
                    return;
                }
                if tx.send(serde_json::from_slice(&buf).unwrap()).is_err() {
                    return;
                }
            }
        });
        Browser {
            child,
            rx,
            pending_events: vec![],
            next: 0,
        }
    }

    fn chrome(env: &Env) -> Browser {
        Browser::launch(env, &[CHROME_ORIGIN])
    }

    fn firefox(env: &Env) -> Browser {
        Browser::launch(env, &["/path/to/app.easytools.engine_dev.json", GECKO_ID])
    }

    fn send_raw(&mut self, msg: &Value) {
        let bytes = serde_json::to_vec(msg).unwrap();
        let stdin = self.child.stdin.as_mut().unwrap();
        stdin
            .write_all(&(bytes.len() as u32).to_le_bytes())
            .unwrap();
        stdin.write_all(&bytes).unwrap();
        stdin.flush().unwrap();
    }

    fn call(&mut self, op: &str, data: Value) -> Value {
        self.next += 1;
        let id = format!("t{}", self.next);
        self.send_raw(&json!({"v": 1, "id": id, "op": op, "data": data}));
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let m = self
                .rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("response in time");
            if m.get("id").and_then(Value::as_str) == Some(id.as_str()) {
                return m;
            }
            if m.get("event").is_some() {
                self.pending_events.push(m);
            }
        }
    }

    fn ok(&mut self, op: &str, data: Value) -> Value {
        let r = self.call(op, data);
        assert_eq!(r["ok"], true, "{op} failed: {r}");
        r["data"].clone()
    }

    fn wait_job(&mut self, job: &str, within: Duration, pred: impl Fn(&Value) -> bool) -> Value {
        let t = Instant::now();
        loop {
            let j = self.ok("job.get", json!({"jobId": job}));
            if pred(&j) {
                return j;
            }
            assert!(t.elapsed() < within, "timeout waiting for job {job}: {j}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn drain_events(&mut self) -> Vec<Value> {
        while let Ok(m) = self.rx.try_recv() {
            if m.get("event").is_some() {
                self.pending_events.push(m);
            }
        }
        std::mem::take(&mut self.pending_events)
    }

    /// What happens to the host when the browser quits.
    fn close(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_stand() -> (Stand, String, tokio::runtime::Runtime) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .unwrap();
    let stand = Stand::default();
    let addr = rt
        .block_on(stand.clone().serve(([127, 0, 0, 1], 0).into()))
        .unwrap();
    (stand, format!("http://127.0.0.1:{}", addr.port()), rt)
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// ТЗ §10 stage 1 + AT02 + AT09 (close): Chrome starts an aria2c download, both
/// "browsers" are closed mid-download, the engine keeps working, Firefox opens and sees
/// the same job and the finished file; SHA-256 matches; the engine exits when idle.
#[test]
fn stage1_close_browsers_mid_download_then_firefox_sees_result() {
    let env = Env::new();
    let (stand, base, _rt) = start_stand();
    let size = 48 * MIB;
    let url = format!("{base}/f/big.bin?size={size}&rate={}", MIB / 2);

    let mut chrome = Browser::chrome(&env);
    let hello = chrome.ok("hello", json!({"protocol": 1, "extensionVersion": "0.1.0"}));
    assert_eq!(hello["protocol"], 1);
    let aria = hello["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "aria2c")
        .unwrap()
        .clone();
    assert_eq!(
        aria["available"], true,
        "aria2c must be available for this test"
    );

    let src = chrome.ok("source.inspect", json!({"url": url}));
    assert_eq!(src["rangeSupported"], true);
    assert_eq!(src["sizeBytes"], size);
    assert_eq!(src["downloader"], "aria2c");
    let key = uuid();
    let created = chrome.ok(
        "job.create",
        json!({"requestKey": key, "sourceId": src["sourceId"], "preset": "original"}),
    );
    let job = created["jobId"].as_str().unwrap().to_string();
    assert_eq!(created["created"], true);

    let running = chrome.wait_job(&job, Duration::from_secs(20), |j| {
        j["bytesDone"].as_u64().unwrap_or(0) > 2 * MIB
    });
    assert_eq!(running["state"], "downloading");
    assert_eq!(running["downloader"], "aria2c");
    let events = chrome.drain_events();
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "job.changed" && e["data"]["jobId"] == job.as_str()),
        "progress events delivered"
    );

    // Close "both browsers": no host process remains.
    chrome.close();
    let done_at_close = running["bytesDone"].as_u64().unwrap();
    std::thread::sleep(Duration::from_secs(3));
    assert!(env.engine_alive(), "engine must survive the browser");

    // Second browser.
    let mut firefox = Browser::firefox(&env);
    firefox.ok("hello", json!({"protocol": 1, "extensionVersion": "0.1.0"}));
    // AT02: the same command repeated after the port broke → same job.
    let again = firefox.ok(
        "job.create",
        json!({"requestKey": key, "sourceId": src["sourceId"], "preset": "original"}),
    );
    assert_eq!(again["jobId"], job.as_str());
    assert_eq!(again["created"], false);

    let mid = firefox.ok("job.get", json!({"jobId": job}));
    assert!(
        mid["bytesDone"].as_u64().unwrap_or(0) > done_at_close,
        "download continued while no browser was open: {mid}"
    );

    let done = firefox.wait_job(&job, Duration::from_secs(90), |j| {
        j["state"] == "completed" || j["state"] == "failed"
    });
    assert_eq!(done["state"], "completed", "{done}");
    let expected = content_sha256("big.bin", 1, size);
    assert_eq!(done["sha256"], expected.as_str());
    let path = PathBuf::from(done["resultPath"].as_str().unwrap());
    assert!(path.starts_with(&env.downloads));
    assert_eq!(easytools_sha(&path), expected);
    assert_eq!(
        files_in(&env.downloads),
        vec!["big.bin".to_string()],
        "one file, no temp leftovers"
    );
    assert!(
        stand
            .stats("big.bin")
            .max_active
            .load(std::sync::atomic::Ordering::SeqCst)
            > 1,
        "parallel connections used"
    );

    // History must not keep the full link.
    let list = firefox.ok("job.list", json!({"scope": "history"}));
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert!(
        !list.to_string().contains("rate="),
        "no URL query in history"
    );

    firefox.close();
    assert!(
        env.wait_engine_exit(Duration::from_secs(10)),
        "engine exits after the idle timeout"
    );
}

fn easytools_sha(p: &Path) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(std::fs::read(p).unwrap());
    hex::encode(h.finalize())
}

/// AT03 (reduced size): with Range off the engine uses one connection; with Range on it
/// uses several. Both results match the source SHA-256.
#[test]
fn at03_range_on_and_off_same_result() {
    let env = Env::new();
    let (stand, base, _rt) = start_stand();
    let size = 24 * MIB;
    let mut b = Browser::chrome(&env);
    b.ok("hello", json!({"protocol": 1, "extensionVersion": "0.1.0"}));
    let mut results = vec![];
    for (name, range) in [("off.bin", 0), ("on.bin", 1)] {
        let src = b.ok(
            "source.inspect",
            json!({"url": format!("{base}/f/{name}?size={size}&range={range}")}),
        );
        assert_eq!(src["rangeSupported"], range == 1);
        assert_eq!(
            src["downloader"],
            if range == 1 { "aria2c" } else { "native" }
        );
        let j = b.ok(
            "job.create",
            json!({"requestKey": uuid(), "sourceId": src["sourceId"], "preset": "original"}),
        );
        let id = j["jobId"].as_str().unwrap().to_string();
        let done = b.wait_job(&id, Duration::from_secs(60), |j| {
            j["state"] == "completed" || j["state"] == "failed"
        });
        assert_eq!(done["state"], "completed", "{done}");
        results.push(done["sha256"].as_str().unwrap().to_string());
        let max = stand
            .stats(name)
            .max_active
            .load(std::sync::atomic::Ordering::SeqCst);
        if range == 0 {
            assert_eq!(max, 1, "no Range → one connection");
            assert_eq!(done["pauseUnavailable"], Value::Null, "finished job");
        } else {
            assert!(max > 1, "Range → several connections, got {max}");
        }
    }
    assert_eq!(results[0], content_sha256("off.bin", 1, size));
    assert_eq!(results[1], content_sha256("on.bin", 1, size));
    b.close();
}

/// AT04: 429 with Retry-After is honoured (no hammering), connection drops resume
/// without corruption, and an ETag change discards partial data instead of splicing.
#[test]
fn at04_rate_limit_network_loss_and_etag_change() {
    let env = Env::new();
    let (stand, base, _rt) = start_stand();
    let mut b = Browser::chrome(&env);
    b.ok("hello", json!({"protocol": 1, "extensionVersion": "0.1.0"}));

    // 429: the inspect itself is rate-limited first.
    let r = b.call(
        "source.inspect",
        json!({"url": format!("{base}/f/rl.bin?size={}&e429=1&ra=2", 2 * MIB)}),
    );
    assert_eq!(r["ok"], false);
    assert_eq!(r["error"]["code"], "RATE_LIMITED");
    assert_eq!(r["error"]["retryAfterMs"], 2000);
    // Two 429s during the job (after the inspect): the engine must wait ≥ 2 s each time.
    let src = b.ok(
        "source.inspect",
        json!({"url": format!("{base}/f/rl2.bin?size={}&e429_after=1&e429=2&ra=2", 2 * MIB)}),
    );
    let j = b.ok(
        "job.create",
        json!({"requestKey": uuid(), "sourceId": src["sourceId"], "preset": "original"}),
    );
    let id = j["jobId"].as_str().unwrap().to_string();
    let done = b.wait_job(&id, Duration::from_secs(40), |j| {
        j["state"] == "completed" || j["state"] == "failed"
    });
    assert_eq!(done["state"], "completed", "{done}");
    assert_eq!(
        stand
            .stats("rl2.bin")
            .rejected_429
            .load(std::sync::atomic::Ordering::SeqCst),
        2
    );
    let times = stand.request_times("rl2.bin");
    // #0 inspect, #1 429, #2 429, #3 probe ok, #4 download
    for w in times[1..4].windows(2) {
        let gap = w[1] - w[0];
        assert!(
            gap >= Duration::from_millis(1900),
            "Retry-After ignored: gap {gap:?}"
        );
    }

    // Network loss twice, Range supported: resume, same SHA, ranged requests used.
    let size = 6 * MIB;
    let src = b.ok(
        "source.inspect",
        json!({"url": format!("{base}/f/drop.bin?size={size}&fail_at={}&fail_count=2", 2 * MIB)}),
    );
    assert_eq!(
        src["downloader"], "native",
        "small file → native downloader"
    );
    let j = b.ok(
        "job.create",
        json!({"requestKey": uuid(), "sourceId": src["sourceId"], "preset": "original"}),
    );
    let id = j["jobId"].as_str().unwrap().to_string();
    let done = b.wait_job(&id, Duration::from_secs(60), |j| {
        j["state"] == "completed" || j["state"] == "failed"
    });
    assert_eq!(done["state"], "completed", "{done}");
    assert_eq!(done["sha256"], content_sha256("drop.bin", 1, size).as_str());
    assert!(
        stand
            .stats("drop.bin")
            .ranged_requests
            .load(std::sync::atomic::Ordering::SeqCst)
            >= 3,
        "resumed with Range"
    );

    // ETag change between a drop and the retry: partial data must be discarded.
    let size = 4 * MIB;
    let src = b.ok(
        "source.inspect",
        json!({"url": format!("{base}/f/chg.bin?size={size}&fail_at={}&rate={}", 2 * MIB, MIB)}),
    );
    let j = b.ok(
        "job.create",
        json!({"requestKey": uuid(), "sourceId": src["sourceId"], "preset": "original"}),
    );
    let id = j["jobId"].as_str().unwrap().to_string();
    b.wait_job(&id, Duration::from_secs(20), |j| {
        j["bytesDone"].as_u64().unwrap_or(0) > 0
    });
    stand.bump_version("chg.bin");
    let done = b.wait_job(&id, Duration::from_secs(60), |j| {
        j["state"] == "completed" || j["state"] == "failed"
    });
    assert_eq!(done["state"], "completed", "{done}");
    assert_eq!(
        done["sha256"],
        content_sha256("chg.bin", 2, size).as_str(),
        "result is entirely the new version"
    );
    b.close();
}

/// AT09 (crash part): the engine is killed with SIGKILL mid-download; the next
/// connection restarts it, the job is recovered and continues to a correct file.
#[test]
fn at09_engine_crash_recovers_and_resumes() {
    let env = Env::new();
    let (stand, base, _rt) = start_stand();
    let size = 32 * MIB;
    let mut b = Browser::chrome(&env);
    b.ok("hello", json!({"protocol": 1, "extensionVersion": "0.1.0"}));
    let src = b.ok(
        "source.inspect",
        json!({"url": format!("{base}/f/crash.bin?size={size}&rate={}", MIB / 2)}),
    );
    let j = b.ok(
        "job.create",
        json!({"requestKey": uuid(), "sourceId": src["sourceId"], "preset": "original"}),
    );
    let id = j["jobId"].as_str().unwrap().to_string();
    b.wait_job(&id, Duration::from_secs(20), |j| {
        j["bytesDone"].as_u64().unwrap_or(0) > 4 * MIB
    });
    let old_pid = env.engine_pid().unwrap();
    env.kill_engine_hard();
    b.close();
    std::thread::sleep(Duration::from_secs(2));
    // aria2c was started with --stop-with-process: no orphan keeps downloading.
    let active = stand
        .stats("crash.bin")
        .active
        .load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(active, 0, "no orphaned downloader after the crash");

    let mut b = Browser::firefox(&env);
    b.ok("hello", json!({"protocol": 1, "extensionVersion": "0.1.0"}));
    assert_ne!(
        env.engine_pid().unwrap(),
        old_pid,
        "a new engine was started"
    );
    let done = b.wait_job(&id, Duration::from_secs(90), |j| {
        j["state"] == "completed" || j["state"] == "failed"
    });
    assert_eq!(done["state"], "completed", "{done}");
    assert_eq!(
        done["sha256"],
        content_sha256("crash.bin", 1, size).as_str()
    );
    assert_eq!(files_in(&env.downloads), vec!["crash.bin".to_string()]);
    // Continued, not restarted: far less than two full copies were transferred.
    let sent = stand
        .stats("crash.bin")
        .bytes_sent
        .load(std::sync::atomic::Ordering::SeqCst) as u64;
    assert!(
        sent < size + size / 4,
        "resume re-downloaded too much: {sent} bytes for {size}"
    );
    b.close();
}

/// AT08 (cancel part) + pause/resume: cancelling one of two jobs leaves the other intact
/// and removes only the cancelled job's work folder.
#[test]
fn at08_cancel_one_of_two_and_pause_resume() {
    let env = Env::new();
    let (_stand, base, _rt) = start_stand();
    let size = 20 * MIB;
    let mut b = Browser::chrome(&env);
    b.ok("hello", json!({"protocol": 1, "extensionVersion": "0.1.0"}));
    let mut ids = vec![];
    for name in ["keep.bin", "drop.bin"] {
        let src = b.ok(
            "source.inspect",
            json!({"url": format!("{base}/f/{name}?size={size}&rate={}", MIB / 4)}),
        );
        let j = b.ok(
            "job.create",
            json!({"requestKey": uuid(), "sourceId": src["sourceId"], "preset": "original"}),
        );
        ids.push(j["jobId"].as_str().unwrap().to_string());
    }
    for id in &ids {
        b.wait_job(id, Duration::from_secs(20), |j| {
            j["bytesDone"].as_u64().unwrap_or(0) > 0
        });
    }
    let tmp_root = env.downloads.join(".easytools-tmp");
    assert!(tmp_root.join(&ids[1]).is_dir());

    // Pause / resume the first one.
    let snap = b.ok("job.get", json!({"jobId": ids[0]}));
    assert!(
        snap["actions"]
            .as_array()
            .unwrap()
            .contains(&json!("pause"))
    );
    b.ok("job.pause", json!({"jobId": ids[0]}));
    let paused = b.wait_job(&ids[0], Duration::from_secs(10), |j| j["state"] == "paused");
    assert!(
        paused["actions"]
            .as_array()
            .unwrap()
            .contains(&json!("resume"))
    );

    b.ok("job.cancel", json!({"jobId": ids[1]}));
    b.wait_job(&ids[1], Duration::from_secs(10), |j| {
        j["state"] == "cancelled"
    });
    assert!(
        !tmp_root.join(&ids[1]).exists(),
        "cancelled job's work folder removed"
    );
    assert!(
        tmp_root.join(&ids[0]).is_dir(),
        "paused job's partial data kept"
    );

    b.ok("job.resume", json!({"jobId": ids[0]}));
    let done = b.wait_job(&ids[0], Duration::from_secs(90), |j| {
        j["state"] == "completed" || j["state"] == "failed"
    });
    assert_eq!(done["state"], "completed", "{done}");
    assert_eq!(done["sha256"], content_sha256("keep.bin", 1, size).as_str());
    assert_eq!(files_in(&env.downloads), vec!["keep.bin".to_string()]);
    b.close();
}

/// AT10 (part): an untrusted extension ID is refused by the host; unsafe links and
/// internal ops are refused; protocol violations do not crash anything.
#[test]
fn at10_untrusted_caller_and_unsafe_input() {
    let env = Env::new();
    for args in [
        vec!["chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"],
        vec!["/x/manifest.json", "evil@example.com"],
        vec![],
    ] {
        let mut b = Browser::launch(&env, &args);
        let m =
            b.rx.recv_timeout(Duration::from_secs(10))
                .expect("refusal message");
        assert_eq!(m["ok"], false);
        assert_eq!(m["error"]["code"], "FORBIDDEN");
        assert!(!b.child.wait().unwrap().success());
    }
    assert!(
        !env.engine_alive(),
        "untrusted callers never start the engine"
    );

    let mut b = Browser::chrome(&env);
    b.ok("hello", json!({"protocol": 1, "extensionVersion": "0.1.0"}));
    // The test override allows loopback only; private ranges stay blocked even here.
    for url in [
        "file:///etc/passwd",
        "http://10.0.0.1/x",
        "http://169.254.169.254/latest/meta-data",
        "http://192.168.1.1/a.bin",
    ] {
        let r = b.call("source.inspect", json!({"url": url}));
        assert_eq!(r["error"]["code"], "UNSAFE_URL", "{url}: {r}");
    }
    let r = b.call(
        "_attach",
        json!({"browser": "chromium", "extensionId": "x", "hostVersion": "1"}),
    );
    assert_eq!(r["ok"], false);
    let r = b.call("job.create", json!({"requestKey": uuid(), "sourceId": "s1", "preset": "original", "ffmpegArgs": "-i /etc/passwd"}));
    assert_eq!(r["error"]["code"], "BAD_REQUEST");
    let r = b.call("hello", json!({"protocol": 0, "extensionVersion": "0"}));
    assert_eq!(r["error"]["code"], "VERSION_INCOMPATIBLE");
    b.send_raw(&json!({"v": 99, "id": "z", "op": "hello"}));
    let r = b.call("settings.get", json!({}));
    assert_eq!(r["ok"], true, "engine still serves after bad input");
    b.close();
}
