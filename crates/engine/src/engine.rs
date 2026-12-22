//! Engine state, command handlers, scheduler, job runner and event emitter.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use easytools_media::tools::{self, Tool};
use easytools_protocol as p;
use easytools_protocol::{
    ErrorAction, ErrorBody, ErrorCode, JobAction, JobSnapshot, JobState, Settings,
};
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast};
use tokio_util::sync::CancellationToken;

use crate::db::{self, Db, JobRow, JobUpdate, NewJob};
use crate::download::{self, DlError, OnProgress, Progress};
use crate::netguard;
use crate::probe::{self, HttpFailure};
use crate::publish;
use crate::{elog, names};

/// Files at least this large go through aria2c when the source supports ranges.
pub const ARIA2_MIN_BYTES: u64 = 16 * 1024 * 1024;
const DISK_MARGIN: u64 = 32 * 1024 * 1024;
const SOURCE_TTL_MS: i64 = 24 * 3600 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopReason {
    Pause,
    Cancel,
    Shutdown,
}

struct Live {
    cancel: CancellationToken,
    reason: Mutex<Option<StopReason>>,
    progress: Mutex<Progress>,
    stage: Mutex<Option<String>>,
}

pub struct Engine {
    pub db: Mutex<Db>,
    pub settings: Mutex<Settings>,
    pub exe_dir: PathBuf,
    pub http: reqwest::Client,
    pub events: broadcast::Sender<Arc<Vec<u8>>>,
    live: Mutex<HashMap<i64, Arc<Live>>>,
    dirty: Mutex<HashSet<i64>>,
    rev: AtomicU64,
    pub wake: Notify,
    pub in_flight: AtomicUsize,
    pub last_activity: Mutex<Instant>,
    pub shutdown: CancellationToken,
    pub idle_timeout: Duration,
    components: Mutex<Option<Vec<p::ComponentInfo>>>,
    pub updater: Option<Arc<crate::update::Updater>>,
}

pub type Result<T> = std::result::Result<T, ErrorBody>;

fn err(code: ErrorCode, msg: impl Into<String>) -> ErrorBody {
    ErrorBody::new(code, msg)
}

fn internal(e: impl std::fmt::Display) -> ErrorBody {
    err(ErrorCode::Internal, e.to_string())
}

pub fn default_settings() -> Settings {
    let mut dl = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("EasyTools");
    if cfg!(debug_assertions)
        && let Some(d) = std::env::var_os("EASYTOOLS_DOWNLOAD_DIR")
    {
        dl = PathBuf::from(d);
    }
    Settings {
        download_dir: dl.to_string_lossy().into_owned(),
        max_downloads: 3,
        max_conversions: 1,
        max_connections_per_file: 8,
        max_connections_per_host: 8,
        fragments_per_job: 4,
        max_retries: 5,
        speed_limit_bps: 0,
        hw_accel: "auto".into(),
        updates_enabled: true,
        shared_queue_acknowledged: false,
    }
}

impl Engine {
    pub fn new(db: Db, exe_dir: PathBuf, idle_timeout: Duration) -> Arc<Engine> {
        let settings = db.load_settings(default_settings());
        let (events, _) = broadcast::channel(1024);
        Arc::new(Engine {
            db: Mutex::new(db),
            settings: Mutex::new(settings),
            exe_dir: exe_dir.clone(),
            http: netguard::http_client(crate::USER_AGENT),
            events,
            live: Default::default(),
            dirty: Default::default(),
            rev: AtomicU64::new(0),
            wake: Notify::new(),
            in_flight: AtomicUsize::new(0),
            last_activity: Mutex::new(Instant::now()),
            shutdown: CancellationToken::new(),
            idle_timeout,
            components: Mutex::new(None),
            updater: crate::update::Updater::new(&exe_dir).map(Arc::new),
        })
    }

    /// Monotonic across restarts: wall-clock microseconds, never repeating.
    fn next_rev(&self) -> u64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_micros() as u64)
            .unwrap_or(0);
        let mut cur = self.rev.load(Ordering::Relaxed);
        loop {
            let next = now.max(cur + 1);
            match self
                .rev
                .compare_exchange(cur, next, Ordering::SeqCst, Ordering::Relaxed)
            {
                Ok(_) => return next,
                Err(c) => cur = c,
            }
        }
    }

    fn update(&self, id: i64, u: JobUpdate) {
        let rev = self.next_rev();
        if let Err(e) = self.db.lock().unwrap().update_job(id, &u, rev) {
            elog!("db update j{id}: {e}");
        }
        self.dirty.lock().unwrap().insert(id);
    }

    pub fn touch(&self) {
        *self.last_activity.lock().unwrap() = Instant::now();
    }

    // ───────────── startup recovery ─────────────

    /// After a crash: running jobs become `interrupted`; downloads with a valid partial
    /// state (Range support + partial file + URL) are queued again to continue.
    pub fn recover(&self) {
        let running = [
            JobState::Inspecting,
            JobState::Downloading,
            JobState::Merging,
            JobState::Converting,
            JobState::Verifying,
        ];
        let rows = self
            .db
            .lock()
            .unwrap()
            .list_jobs(Some(&running), None, None, 10_000)
            .unwrap_or_default();
        for j in rows {
            let resumable = j.url.is_some()
                && j.range_supported
                && j.temp_dir
                    .as_deref()
                    .map(|d| Path::new(d).is_dir())
                    .unwrap_or(false);
            elog!(
                "recover j{}: {} -> {}",
                j.id,
                j.state.as_str(),
                if resumable {
                    "queued (resume)"
                } else {
                    "interrupted"
                }
            );
            self.update(
                j.id,
                JobUpdate {
                    state: Some(if resumable {
                        JobState::Queued
                    } else {
                        JobState::Interrupted
                    }),
                    stage: Some(None),
                    error: Some(if resumable {
                        None
                    } else {
                        Some(err(ErrorCode::Interrupted, "engine stopped unexpectedly"))
                    }),
                    ..Default::default()
                },
            );
        }
        let _ = self.db.lock().unwrap().purge_sources(SOURCE_TTL_MS);
    }

    // ───────────── snapshots & events ─────────────

    fn snapshot(&self, j: &JobRow) -> JobSnapshot {
        let live = self.live.lock().unwrap().get(&j.id).cloned();
        let (mut done, mut total, mut speed, mut eta, mut conns, mut stage) = (
            j.bytes_done,
            j.bytes_total,
            None,
            None,
            j.connections,
            j.stage.clone(),
        );
        if let Some(l) = &live {
            let pr = *l.progress.lock().unwrap();
            if pr.done > 0 || pr.total.is_some() {
                done = Some(pr.done);
                total = pr.total.or(total);
                speed = pr.speed_bps;
                eta = pr.eta_sec;
                conns = pr.connections.or(conns);
            }
            if let Some(s) = l.stage.lock().unwrap().clone() {
                stage = Some(s);
            }
        }
        let mut actions = vec![];
        let mut pause_unavailable = None;
        match j.state {
            JobState::Queued => actions.push(JobAction::Cancel),
            s if s.is_running() => {
                if j.range_supported {
                    actions.push(JobAction::Pause);
                } else {
                    pause_unavailable = Some("noRange".to_string());
                }
                actions.push(JobAction::Cancel);
            }
            JobState::Paused => actions.extend([JobAction::Resume, JobAction::Cancel]),
            JobState::Completed => actions.extend([JobAction::Reveal, JobAction::Remove]),
            _ => actions.extend([JobAction::Retry, JobAction::Remove]),
        }
        let progress = match (done, total) {
            (Some(d), Some(t)) if t > 0 => Some((d as f64 / t as f64).min(1.0)),
            _ if j.state == JobState::Completed => Some(1.0),
            _ => None,
        };
        JobSnapshot {
            job_id: db::job_id(j.id),
            revision: self.next_rev(),
            state: j.state,
            stage,
            title: j.title.clone(),
            file_name: j.file_name.clone(),
            host: j.host.clone(),
            preset: j.preset.clone(),
            priority: j.priority,
            bytes_done: done,
            bytes_total: total,
            speed_bps: if j.state.is_running() { speed } else { None },
            eta_sec: if j.state.is_running() { eta } else { None },
            progress,
            connections: if j.state.is_running() { conns } else { None },
            downloader: j.downloader.clone(),
            result_path: j.result_path.clone(),
            sha256: j.sha256.clone(),
            error: j.error.clone(),
            actions,
            pause_unavailable,
            created_at: j.created_at,
            updated_at: j.updated_at,
            finished_at: j.finished_at,
        }
    }

    /// Every 250 ms publish one snapshot per changed job: ≤ 4 events/s per job.
    pub async fn emitter(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_millis(
            1000 / p::MAX_EVENTS_PER_JOB_PER_SEC as u64,
        ));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                _ = self.shutdown.cancelled() => return,
            }
            let ids: Vec<i64> = self.dirty.lock().unwrap().drain().collect();
            for id in ids {
                let row = self.db.lock().unwrap().get_job(id).ok().flatten();
                if let Some(row) = row {
                    let ev = p::Event::new(p::EventKind::JobChanged(self.snapshot(&row)));
                    if let Ok(bytes) = serde_json::to_vec(&ev) {
                        let _ = self.events.send(Arc::new(bytes));
                    }
                }
            }
        }
    }

    pub fn broadcast_stopping(&self, reason: &str) {
        let ev = p::Event::new(p::EventKind::EngineStopping(p::StoppingInfo {
            reason: reason.into(),
        }));
        if let Ok(bytes) = serde_json::to_vec(&ev) {
            let _ = self.events.send(Arc::new(bytes));
        }
    }

    // ───────────── idle ─────────────

    /// No running or queued jobs, no requests in flight, and no request for `idle_timeout`.
    pub fn is_idle(&self) -> bool {
        if !self.live.lock().unwrap().is_empty()
            || self.in_flight.load(Ordering::SeqCst) > 0
            || self.updater.as_ref().is_some_and(|u| u.busy())
        {
            return false;
        }
        let queued = self
            .db
            .lock()
            .unwrap()
            .count_in(&[JobState::Queued])
            .unwrap_or(1);
        queued == 0 && self.last_activity.lock().unwrap().elapsed() >= self.idle_timeout
    }

    /// Nothing running or queued (an update may switch versions).
    pub fn no_active_jobs(&self) -> bool {
        self.live.lock().unwrap().is_empty()
            && self
                .db
                .lock()
                .unwrap()
                .count_in(&[JobState::Queued])
                .is_ok_and(|n| n == 0)
    }

    pub fn stop_all_for_shutdown(&self) {
        for l in self.live.lock().unwrap().values() {
            *l.reason.lock().unwrap() = Some(StopReason::Shutdown);
            l.cancel.cancel();
        }
    }

    pub fn running_count(&self) -> usize {
        self.live.lock().unwrap().len()
    }

    // ───────────── command dispatch ─────────────

    pub async fn handle(self: &Arc<Self>, cmd: p::Command) -> Result<Value> {
        use p::Command as C;
        match cmd {
            C::Attach(_) => Ok(json!({})),
            C::Hello(h) => self.hello(h).await,
            C::SourceInspect(r) => self.inspect(r).await,
            C::JobCreate(r) => self.create(r),
            C::JobList(r) => self.list(r),
            C::JobGet(r) => {
                let row = self.job(&r.job_id)?;
                Ok(serde_json::to_value(self.snapshot(&row)).unwrap())
            }
            C::JobPause(r) => self.pause(&r.job_id),
            C::JobResume(r) => self.resume(&r.job_id),
            C::JobCancel(r) => self.cancel(&r.job_id),
            C::JobRetry(r) => self.retry(&r.job_id),
            C::JobPriority(r) => {
                let row = self.job(&r.job_id)?;
                self.update(
                    row.id,
                    JobUpdate {
                        priority: Some(r.priority.clamp(-10, 10)),
                        ..Default::default()
                    },
                );
                self.wake.notify_one();
                Ok(json!({}))
            }
            C::ResultReveal(r) => {
                let row = self.job(&r.job_id)?;
                let path = row
                    .result_path
                    .filter(|_| row.state == JobState::Completed)
                    .map(PathBuf::from);
                match path {
                    Some(p) if p.exists() => {
                        crate::proc::reveal(&p)
                            .map_err(|e| err(ErrorCode::FolderAccess, e.to_string()))?;
                        Ok(json!({}))
                    }
                    _ => Err(err(ErrorCode::NotFound, "result file is missing")),
                }
            }
            C::HistoryClear(r) => {
                let id = match r.job_id {
                    Some(s) => Some(
                        db::parse_job_id(&s)
                            .ok_or_else(|| err(ErrorCode::NotFound, "no such job"))?,
                    ),
                    None => None,
                };
                let n = self.db.lock().unwrap().hide_history(id).map_err(internal)?;
                Ok(json!({ "removed": n }))
            }
            C::SettingsGet => {
                Ok(serde_json::to_value(self.settings.lock().unwrap().clone()).unwrap())
            }
            C::SettingsUpdate(patch) => self.update_settings(patch),
            C::UpdatesCheck => {
                let Some(u) = self.updater.clone() else {
                    return Ok(serde_json::to_value(crate::update::Updater::unsupported()).unwrap());
                };
                u.check(&self.http).await;
                if self.no_active_jobs() {
                    u.apply();
                }
                Ok(serde_json::to_value(u.status()).unwrap())
            }
            C::UpdatesApply => {
                let Some(u) = self.updater.clone() else {
                    return Ok(serde_json::to_value(crate::update::Updater::unsupported()).unwrap());
                };
                if !self.no_active_jobs() {
                    return Err(err(
                        ErrorCode::Busy,
                        "jobs are running; the update waits for them",
                    ));
                }
                Ok(serde_json::to_value(u.apply()).unwrap())
            }
            C::SourcePickFile | C::OutputPickFolder => Err(err(
                ErrorCode::UnsupportedAction,
                "not implemented in this build (stage 1)",
            )),
        }
    }

    fn job(&self, id: &str) -> Result<JobRow> {
        let n = db::parse_job_id(id).ok_or_else(|| err(ErrorCode::NotFound, "no such job"))?;
        self.db
            .lock()
            .unwrap()
            .get_job(n)
            .map_err(internal)?
            .ok_or_else(|| err(ErrorCode::NotFound, "no such job"))
    }

    async fn hello(&self, h: p::HelloRequest) -> Result<Value> {
        if h.protocol < p::MIN_PROTOCOL_VERSION {
            return Err(err(
                ErrorCode::VersionIncompatible,
                format!("extension protocol {} is too old", h.protocol),
            ));
        }
        let components = self.components().await;
        let first_run = !self.settings.lock().unwrap().shared_queue_acknowledged;
        Ok(serde_json::to_value(p::HelloResponse {
            protocol: p::PROTOCOL_VERSION.min(h.protocol),
            min_protocol: p::MIN_PROTOCOL_VERSION,
            engine_version: env!("CARGO_PKG_VERSION").into(),
            platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
            components,
            first_run,
        })
        .unwrap())
    }

    async fn components(&self) -> Vec<p::ComponentInfo> {
        if let Some(c) = self.components.lock().unwrap().clone() {
            return c;
        }
        let mut out = vec![];
        for t in Tool::ALL {
            let path = tools::locate(t, &self.exe_dir);
            let version = match &path {
                Some(path) => tool_version(t, path).await,
                None => None,
            };
            out.push(p::ComponentInfo {
                name: t.name().into(),
                version,
                available: path.is_some(),
            });
        }
        *self.components.lock().unwrap() = Some(out.clone());
        out
    }

    async fn inspect(&self, r: p::InspectRequest) -> Result<Value> {
        let url = netguard::parse_untrusted(&r.url)
            .map_err(|e| err(ErrorCode::UnsafeUrl, format!("{e:?}")))?;
        let pr = probe::probe(&self.http, &url).await.map_err(http_error)?;
        if pr
            .content_type
            .as_deref()
            .is_some_and(|c| c == "text/html" || c == "application/xhtml+xml")
        {
            return Err(err(
                ErrorCode::UnsupportedAction,
                "web pages are handled by yt-dlp (stage 2, not in this build)",
            ));
        }
        let host = pr.final_url.host_str().unwrap_or("").to_string();
        let file_name = names::safe_name(pr.file_name.as_deref().unwrap_or(""), "download");
        let aria = self.tool(Tool::Aria2c).is_some();
        let downloader = if pr.range_supported && pr.size.unwrap_or(0) >= ARIA2_MIN_BYTES && aria {
            "aria2c"
        } else {
            "native"
        };
        let info = json!({
            "finalUrl": pr.final_url.as_str(),
            "rangeSupported": pr.range_supported,
            "size": pr.size,
            "etag": pr.etag,
            "lastModified": pr.last_modified,
            "contentType": pr.content_type,
            "fileName": file_name,
            "host": host,
        });
        let id = self
            .db
            .lock()
            .unwrap()
            .insert_source("direct", url.as_str(), &info.to_string())
            .map_err(internal)?;
        elog!(
            "inspect s{id}: {} range={} size={:?}",
            netguard::redact(&url),
            pr.range_supported,
            pr.size
        );
        Ok(serde_json::to_value(p::SourceInfo {
            source_id: db::source_id(id),
            kind: p::SourceKind::Direct,
            title: file_name.clone(),
            file_name,
            host,
            size_bytes: pr.size,
            size_estimated: false,
            range_supported: pr.range_supported,
            content_type: pr.content_type,
            duration_sec: None,
            downloader: downloader.into(),
            presets: vec!["original".into()],
        })
        .unwrap())
    }

    fn tool(&self, t: Tool) -> Option<PathBuf> {
        tools::locate(t, &self.exe_dir)
    }

    fn create(&self, r: p::JobCreateRequest) -> Result<Value> {
        let key = r.request_key.trim();
        if key.is_empty()
            || key.len() > 64
            || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err(err(ErrorCode::BadRequest, "requestKey must be a UUID"));
        }
        let db = self.db.lock().unwrap();
        if let Some(existing) = db.find_by_request_key(key).map_err(internal)? {
            return Ok(serde_json::to_value(p::JobCreateResponse {
                job_id: db::job_id(existing.id),
                state: existing.state,
                created: false,
            })
            .unwrap());
        }
        let sid = db::parse_source_id(&r.source_id)
            .ok_or_else(|| err(ErrorCode::NotFound, "unknown source"))?;
        let (kind, url, info) = db.get_source(sid).map_err(internal)?.ok_or_else(|| {
            err(
                ErrorCode::SourceExpired,
                "source expired, inspect the link again",
            )
        })?;
        if kind != "direct" {
            return Err(err(
                ErrorCode::UnsupportedAction,
                "only direct files in this build",
            ));
        }
        if r.preset != "original" {
            return Err(err(
                ErrorCode::UnsupportedAction,
                "only the 'original' preset is available for direct files in this build",
            ));
        }
        let info: Value = serde_json::from_str(&info).map_err(internal)?;
        let target_dir = self.settings.lock().unwrap().download_dir.clone();
        let size = info["size"].as_u64();
        if let (Some(size), Some(free)) = (size, publish::available_space(Path::new(&target_dir)))
            && free < size + DISK_MARGIN
        {
            let mut e = err(
                ErrorCode::DiskFull,
                format!("need {} bytes, {} free", size + DISK_MARGIN, free),
            );
            e.retryable = true;
            return Err(e);
        }
        let file_name = info["fileName"].as_str().unwrap_or("download").to_string();
        let id = db
            .insert_job(&NewJob {
                request_key: key,
                kind: "direct",
                url: &url,
                host: info["host"].as_str().unwrap_or(""),
                title: &file_name,
                file_name: &file_name,
                preset: &r.preset,
                params: &json!({ "bitrateKbps": r.bitrate_kbps }).to_string(),
                target_dir: &target_dir,
                bytes_total: size,
                range_supported: info["rangeSupported"].as_bool().unwrap_or(false),
                etag: info["etag"].as_str(),
                last_modified: info["lastModified"].as_str(),
                revision: self.next_rev(),
            })
            .map_err(internal)?;
        drop(db);
        elog!("job j{id} created from s{sid}");
        self.dirty.lock().unwrap().insert(id);
        self.wake.notify_one();
        Ok(serde_json::to_value(p::JobCreateResponse {
            job_id: db::job_id(id),
            state: JobState::Queued,
            created: true,
        })
        .unwrap())
    }

    fn list(&self, r: p::JobListRequest) -> Result<Value> {
        let limit = r.limit.unwrap_or(50).clamp(1, p::MAX_PAGE);
        let states: Option<Vec<JobState>> = match r.scope.unwrap_or_default() {
            p::ListScope::All => None,
            p::ListScope::Active => Some(vec![
                JobState::Queued,
                JobState::Inspecting,
                JobState::Downloading,
                JobState::Paused,
                JobState::Merging,
                JobState::Converting,
                JobState::Verifying,
                JobState::Interrupted,
            ]),
            p::ListScope::History => Some(vec![
                JobState::Completed,
                JobState::Failed,
                JobState::Cancelled,
            ]),
        };
        let cursor = match r.cursor {
            Some(c) => {
                Some(db::parse_job_id(&c).ok_or_else(|| err(ErrorCode::BadRequest, "bad cursor"))?)
            }
            None => None,
        };
        let query = r.query.map(|q| q.chars().take(200).collect::<String>());
        let rows = self
            .db
            .lock()
            .unwrap()
            .list_jobs(states.as_deref(), query.as_deref(), cursor, limit)
            .map_err(internal)?;
        let next_cursor = if rows.len() as u32 == limit {
            rows.last().map(|j| db::job_id(j.id))
        } else {
            None
        };
        let items = rows.iter().map(|j| self.snapshot(j)).collect();
        Ok(serde_json::to_value(p::JobListResponse { items, next_cursor }).unwrap())
    }

    fn stop_live(&self, id: i64, reason: StopReason) -> bool {
        if let Some(l) = self.live.lock().unwrap().get(&id) {
            *l.reason.lock().unwrap() = Some(reason);
            l.cancel.cancel();
            return true;
        }
        false
    }

    fn pause(&self, id: &str) -> Result<Value> {
        let j = self.job(id)?;
        match j.state {
            JobState::Queued => {
                self.update(
                    j.id,
                    JobUpdate {
                        state: Some(JobState::Paused),
                        ..Default::default()
                    },
                );
                Ok(json!({}))
            }
            s if s.is_running() && j.range_supported => {
                self.stop_live(j.id, StopReason::Pause);
                Ok(json!({}))
            }
            s if s.is_running() => Err(err(
                ErrorCode::UnsupportedAction,
                "source has no Range support; pausing would restart from zero",
            )),
            _ => Err(err(
                ErrorCode::UnsupportedAction,
                "job cannot be paused in this state",
            )),
        }
    }

    fn resume(&self, id: &str) -> Result<Value> {
        let j = self.job(id)?;
        if j.state != JobState::Paused {
            return Err(err(ErrorCode::UnsupportedAction, "job is not paused"));
        }
        self.update(
            j.id,
            JobUpdate {
                state: Some(JobState::Queued),
                error: Some(None),
                ..Default::default()
            },
        );
        self.wake.notify_one();
        Ok(json!({}))
    }

    fn cancel(&self, id: &str) -> Result<Value> {
        let j = self.job(id)?;
        if j.state.is_final() {
            return Err(err(ErrorCode::UnsupportedAction, "job already finished"));
        }
        if !self.stop_live(j.id, StopReason::Cancel) {
            remove_temp(j.temp_dir.as_deref());
            self.update(
                j.id,
                JobUpdate {
                    state: Some(JobState::Cancelled),
                    stage: Some(None),
                    url: Some(None),
                    temp_dir: Some(None),
                    finished_at: Some(Some(db::now_ms())),
                    ..Default::default()
                },
            );
        }
        Ok(json!({}))
    }

    fn retry(&self, id: &str) -> Result<Value> {
        let j = self.job(id)?;
        if !matches!(
            j.state,
            JobState::Failed | JobState::Cancelled | JobState::Interrupted
        ) {
            return Err(err(
                ErrorCode::UnsupportedAction,
                "only failed, cancelled or interrupted jobs can be retried",
            ));
        }
        if j.url.is_none() {
            let mut e = err(
                ErrorCode::SourceExpired,
                "the link is no longer stored; paste it again",
            );
            e.action = Some(ErrorAction::ReenterLink);
            return Err(e);
        }
        self.update(
            j.id,
            JobUpdate {
                state: Some(JobState::Queued),
                attempts: Some(0),
                error: Some(None),
                finished_at: Some(None),
                ..Default::default()
            },
        );
        self.wake.notify_one();
        Ok(json!({}))
    }

    fn update_settings(&self, patch: p::SettingsPatch) -> Result<Value> {
        fn range(v: Option<u32>, lo: u32, hi: u32, name: &str) -> Result<Option<u32>> {
            match v {
                Some(x) if x < lo || x > hi => Err(err(
                    ErrorCode::BadRequest,
                    format!("{name} must be {lo}..={hi}"),
                )),
                _ => Ok(v),
            }
        }
        let mut s = self.settings.lock().unwrap().clone();
        if let Some(v) = range(patch.max_downloads, 1, 10, "maxDownloads")? {
            s.max_downloads = v;
        }
        if let Some(v) = range(patch.max_conversions, 1, 4, "maxConversions")? {
            s.max_conversions = v;
        }
        if let Some(v) = range(
            patch.max_connections_per_file,
            1,
            16,
            "maxConnectionsPerFile",
        )? {
            s.max_connections_per_file = v;
        }
        if let Some(v) = range(
            patch.max_connections_per_host,
            1,
            16,
            "maxConnectionsPerHost",
        )? {
            s.max_connections_per_host = v;
        }
        if let Some(v) = range(patch.fragments_per_job, 1, 16, "fragmentsPerJob")? {
            s.fragments_per_job = v;
        }
        if let Some(v) = range(patch.max_retries, 0, 10, "maxRetries")? {
            s.max_retries = v;
        }
        if let Some(v) = patch.speed_limit_bps {
            s.speed_limit_bps = v;
        }
        if let Some(v) = patch.hw_accel {
            if !["auto", "cpu", "nvenc", "amf", "qsv", "videotoolbox"].contains(&v.as_str()) {
                return Err(err(ErrorCode::BadRequest, "unknown hwAccel"));
            }
            s.hw_accel = v;
        }
        if let Some(v) = patch.updates_enabled {
            s.updates_enabled = v;
        }
        if let Some(v) = patch.shared_queue_acknowledged {
            s.shared_queue_acknowledged = v;
        }
        self.db
            .lock()
            .unwrap()
            .save_settings(&s)
            .map_err(internal)?;
        *self.settings.lock().unwrap() = s.clone();
        self.wake.notify_one();
        Ok(serde_json::to_value(s).unwrap())
    }

    // ───────────── scheduler ─────────────

    pub async fn scheduler(self: Arc<Self>) {
        loop {
            tokio::select! {
                _ = self.wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                _ = self.shutdown.cancelled() => return,
            }
            let max = self.settings.lock().unwrap().max_downloads as usize;
            let running = self.live.lock().unwrap().len();
            if running >= max {
                continue;
            }
            let queued = self.db.lock().unwrap().queued().unwrap_or_default();
            for j in queued.into_iter().take(max - running) {
                self.start(j);
            }
        }
    }

    fn start(self: &Arc<Self>, j: JobRow) {
        let live = Arc::new(Live {
            cancel: self.shutdown.child_token(),
            reason: Mutex::new(None),
            progress: Mutex::new(Progress {
                done: j.bytes_done.unwrap_or(0),
                total: j.bytes_total,
                ..Default::default()
            }),
            stage: Mutex::new(Some("probe".into())),
        });
        self.live.lock().unwrap().insert(j.id, live.clone());
        self.update(
            j.id,
            JobUpdate {
                state: Some(JobState::Downloading),
                stage: Some(Some("probe".into())),
                ..Default::default()
            },
        );
        let me = self.clone();
        tokio::spawn(async move {
            let id = j.id;
            let result = me.run_direct(j, &live).await;
            me.finish(id, &live, result);
        });
    }

    fn finish(&self, id: i64, live: &Live, result: std::result::Result<(), ErrorBody>) {
        let reason = *live.reason.lock().unwrap();
        let job = self.db.lock().unwrap().get_job(id).ok().flatten();
        let pr = *live.progress.lock().unwrap();
        match (result, reason) {
            (Ok(()), _) => {}
            (Err(_), Some(StopReason::Pause)) => {
                self.update(
                    id,
                    JobUpdate {
                        state: Some(JobState::Paused),
                        stage: Some(None),
                        bytes_done: Some(Some(pr.done)),
                        ..Default::default()
                    },
                );
            }
            (Err(_), Some(StopReason::Cancel)) => {
                remove_temp(job.as_ref().and_then(|j| j.temp_dir.as_deref()));
                self.update(
                    id,
                    JobUpdate {
                        state: Some(JobState::Cancelled),
                        stage: Some(None),
                        url: Some(None),
                        temp_dir: Some(None),
                        finished_at: Some(Some(db::now_ms())),
                        ..Default::default()
                    },
                );
            }
            (Err(_), Some(StopReason::Shutdown)) => {
                self.update(
                    id,
                    JobUpdate {
                        state: Some(JobState::Interrupted),
                        stage: Some(None),
                        bytes_done: Some(Some(pr.done)),
                        error: Some(Some(err(ErrorCode::Interrupted, "engine was stopped"))),
                        ..Default::default()
                    },
                );
            }
            (Err(e), None) => {
                elog!("job j{id} failed: {:?} {}", e.code, e.message);
                self.update(
                    id,
                    JobUpdate {
                        state: Some(JobState::Failed),
                        stage: Some(None),
                        bytes_done: Some(Some(pr.done)),
                        error: Some(Some(e)),
                        finished_at: Some(Some(db::now_ms())),
                        ..Default::default()
                    },
                );
            }
        }
        self.live.lock().unwrap().remove(&id);
        self.dirty.lock().unwrap().insert(id);
        self.touch();
        self.wake.notify_one();
    }

    fn set_stage(&self, id: i64, live: &Live, stage: &str) {
        *live.stage.lock().unwrap() = Some(stage.into());
        self.update(
            id,
            JobUpdate {
                stage: Some(Some(stage.into())),
                ..Default::default()
            },
        );
    }

    async fn run_direct(
        self: &Arc<Self>,
        j: JobRow,
        live: &Arc<Live>,
    ) -> std::result::Result<(), ErrorBody> {
        let id = j.id;
        let url_s = j
            .url
            .clone()
            .ok_or_else(|| err(ErrorCode::SourceExpired, "link not stored; paste it again"))?;
        let url = netguard::parse_untrusted(&url_s)
            .map_err(|e| err(ErrorCode::UnsafeUrl, format!("{e:?}")))?;
        let target_dir = PathBuf::from(&j.target_dir);
        let temp_dir = match &j.temp_dir {
            Some(d) => PathBuf::from(d),
            None => target_dir.join(".easytools-tmp").join(db::job_id(id)),
        };
        std::fs::create_dir_all(&temp_dir).map_err(|e| {
            err(
                ErrorCode::FolderAccess,
                format!("cannot create work folder: {}", e.kind()),
            )
        })?;
        self.update(
            id,
            JobUpdate {
                temp_dir: Some(Some(temp_dir.to_string_lossy().into_owned())),
                ..Default::default()
            },
        );

        let part = temp_dir.join("data.part");
        let (settings, aria_tool) = (
            self.settings.lock().unwrap().clone(),
            self.tool(Tool::Aria2c),
        );
        let mut connections = settings
            .max_connections_per_file
            .min(settings.max_connections_per_host)
            .max(1);
        let mut attempts = j.attempts;
        let mut use_native = j.downloader.as_deref() == Some("native");
        let (mut etag, mut last_modified, mut size) =
            (j.etag.clone(), j.last_modified.clone(), j.bytes_total);
        let mut changed_restarts = 0u32;

        let on: OnProgress = {
            let me = self.clone();
            let live = live.clone();
            let last_db = Arc::new(Mutex::new(Instant::now()));
            Arc::new(move |pr: Progress| {
                *live.progress.lock().unwrap() = pr;
                me.dirty.lock().unwrap().insert(id);
                let mut t = last_db.lock().unwrap();
                if t.elapsed() >= Duration::from_secs(2) {
                    *t = Instant::now();
                    let _ = me.db.lock().unwrap().update_job(
                        id,
                        &JobUpdate {
                            bytes_done: Some(Some(pr.done)),
                            ..Default::default()
                        },
                        0,
                    );
                }
            })
        };

        loop {
            if live.cancel.is_cancelled() {
                return Err(err(ErrorCode::Cancelled, "stopped"));
            }
            self.set_stage(id, live, "probe");
            let outcome: std::result::Result<(), DlError> = async {
                let pr = probe::probe(&self.http, &url)
                    .await
                    .map_err(DlError::Http)?;
                let has_partial = temp_dir
                    .read_dir()
                    .map(|mut d| d.next().is_some())
                    .unwrap_or(false);
                let changed = (etag.is_some() && pr.etag.is_some() && etag != pr.etag)
                    || (etag.is_none()
                        && last_modified.is_some()
                        && pr.last_modified.is_some()
                        && last_modified != pr.last_modified)
                    || (size.is_some() && pr.size.is_some() && size != pr.size);
                if changed && has_partial {
                    return Err(DlError::SourceChanged);
                }
                etag = pr.etag.clone();
                last_modified = pr.last_modified.clone();
                size = pr.size;
                let downloader = if !use_native
                    && pr.range_supported
                    && pr.size.unwrap_or(0) >= ARIA2_MIN_BYTES
                    && aria_tool.is_some()
                {
                    "aria2c"
                } else {
                    "native"
                };
                self.update(
                    id,
                    JobUpdate {
                        etag: Some(etag.clone()),
                        last_modified: Some(last_modified.clone()),
                        bytes_total: Some(size),
                        range_supported: Some(pr.range_supported),
                        downloader: Some(Some(downloader.into())),
                        connections: Some(Some(if downloader == "aria2c" {
                            connections
                        } else {
                            1
                        })),
                        ..Default::default()
                    },
                );
                if let Some(total) = size {
                    let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                    let need = total.saturating_sub(have) + DISK_MARGIN;
                    if publish::available_space(&temp_dir).is_some_and(|free| free < need) {
                        return Err(DlError::Disk);
                    }
                }
                self.set_stage(id, live, downloader);
                let limit = settings.speed_limit_bps / (self.running_count().max(1) as u64);
                if downloader == "aria2c" {
                    download::aria2(
                        download::AriaJob {
                            tool: aria_tool.as_deref().unwrap(),
                            url: &url,
                            dir: &temp_dir,
                            out_name: "data.part",
                            connections,
                            speed_limit_bps: limit,
                            expected_size: size,
                        },
                        &live.cancel,
                        &on,
                    )
                    .await
                } else {
                    download::native(
                        download::NativeJob {
                            client: &self.http,
                            url: &url,
                            part: &part,
                            validators: download::Validators {
                                etag: etag.as_deref(),
                                last_modified: last_modified.as_deref(),
                                size,
                            },
                            range_supported: pr.range_supported,
                            speed_limit_bps: limit,
                        },
                        &live.cancel,
                        &on,
                    )
                    .await
                }
            }
            .await;

            let failure = match outcome {
                Ok(()) => break,
                Err(DlError::Cancelled) => return Err(err(ErrorCode::Cancelled, "stopped")),
                Err(e) => e,
            };
            // Decide: retry (one level only), switch downloader, or fail.
            let mut wait = backoff(attempts);
            let error = match &failure {
                DlError::Cancelled => return Err(err(ErrorCode::Cancelled, "stopped")),
                DlError::Http(HttpFailure::RateLimited(ra)) => {
                    connections = (connections / 2).max(1);
                    if let Some(ra) = ra {
                        wait = (*ra).min(Duration::from_secs(600));
                    }
                    let mut e = err(ErrorCode::RateLimited, "source answered 429");
                    e.retry_after_ms = Some(wait.as_millis() as u64);
                    e
                }
                DlError::Http(HttpFailure::Network(m)) => {
                    err(ErrorCode::NetworkLost, format!("network: {m}"))
                }
                DlError::Http(HttpFailure::Server(s)) => {
                    err(ErrorCode::SourceUnavailable, format!("HTTP {s}"))
                }
                DlError::Http(HttpFailure::Forbidden(s)) => {
                    return Err(err(ErrorCode::SourceForbidden, format!("HTTP {s}")));
                }
                DlError::Http(HttpFailure::NotFound(s)) => {
                    let mut e = err(ErrorCode::SourceUnavailable, format!("HTTP {s}"));
                    e.retryable = false;
                    return Err(e);
                }
                DlError::Http(HttpFailure::Blocked(m)) => {
                    return Err(err(ErrorCode::UnsafeUrl, format!("blocked {m}")));
                }
                DlError::Http(HttpFailure::Unsupported(s)) => {
                    let mut e = err(ErrorCode::SourceUnavailable, format!("HTTP {s}"));
                    e.retryable = false;
                    return Err(e);
                }
                DlError::Disk => return Err(err(ErrorCode::DiskFull, "not enough free space")),
                DlError::Io(m) => {
                    return Err(err(ErrorCode::FolderAccess, format!("file error: {m}")));
                }
                DlError::SourceChanged => {
                    // Never splice two versions: drop the partial data and start over.
                    elog!("job j{id}: source changed, discarding partial data");
                    wipe_dir(&temp_dir);
                    etag = None;
                    last_modified = None;
                    size = None;
                    *live.progress.lock().unwrap() = Progress::default();
                    self.update(
                        id,
                        JobUpdate {
                            bytes_done: Some(Some(0)),
                            ..Default::default()
                        },
                    );
                    changed_restarts += 1;
                    if changed_restarts > 2 {
                        return Err(err(ErrorCode::SourceChanged, "source keeps changing"));
                    }
                    continue;
                }
                DlError::AriaFailed(m) => {
                    // Fall back to the native downloader; aria2c partials are sparse, start clean.
                    elog!("job j{id}: aria2c failed ({m}), switching to native downloader");
                    use_native = true;
                    wipe_dir(&temp_dir);
                    *live.progress.lock().unwrap() = Progress::default();
                    continue;
                }
            };
            attempts += 1;
            self.update(
                id,
                JobUpdate {
                    attempts: Some(attempts),
                    error: Some(Some(error.clone())),
                    ..Default::default()
                },
            );
            if attempts > settings.max_retries {
                return Err(error);
            }
            elog!(
                "job j{id}: attempt {attempts} failed ({:?}), retry in {:?}",
                error.code,
                wait
            );
            self.set_stage(id, live, "waiting");
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = live.cancel.cancelled() => return Err(err(ErrorCode::Cancelled, "stopped")),
            }
        }

        // ── verify ──
        self.update(
            id,
            JobUpdate {
                state: Some(JobState::Verifying),
                error: Some(None),
                ..Default::default()
            },
        );
        self.set_stage(id, live, "sha256");
        let actual = std::fs::metadata(&part)
            .map(|m| m.len())
            .map_err(|e| err(ErrorCode::FolderAccess, e.kind().to_string()))?;
        if let Some(total) = size
            && actual != total
        {
            wipe_dir(&temp_dir);
            return Err(err(
                ErrorCode::SourceChanged,
                format!("size mismatch: got {actual}, expected {total}"),
            ));
        }
        let part2 = part.clone();
        let sha = tokio::task::spawn_blocking(move || publish::sha256_file(&part2))
            .await
            .map_err(internal)?
            .map_err(|e| err(ErrorCode::FolderAccess, e.kind().to_string()))?;

        // ── publish ──
        self.set_stage(id, live, "publish");
        let result = publish::publish(&part, &target_dir, &j.file_name).map_err(|e| {
            if download::is_disk_full(&e) {
                err(ErrorCode::DiskFull, "disk full")
            } else {
                err(ErrorCode::FolderAccess, e.kind().to_string())
            }
        })?;
        remove_temp(Some(&temp_dir.to_string_lossy()));
        let file_name = result
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        elog!("job j{id} completed: {} bytes sha256={sha}", actual);
        self.update(
            id,
            JobUpdate {
                state: Some(JobState::Completed),
                stage: Some(None),
                url: Some(None), // do not keep signed links in history
                temp_dir: Some(None),
                result_path: Some(Some(result.to_string_lossy().into_owned())),
                file_name: Some(file_name),
                sha256: Some(Some(sha)),
                bytes_done: Some(Some(actual)),
                bytes_total: Some(Some(actual)),
                error: Some(None),
                finished_at: Some(Some(db::now_ms())),
                ..Default::default()
            },
        );
        Ok(())
    }
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_secs((1u64 << attempt.min(6)).min(60))
}

fn wipe_dir(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Remove a job work folder, then the shared `.easytools-tmp` parent if empty.
/// Only folders inside `.easytools-tmp` are ever removed.
fn remove_temp(dir: Option<&str>) {
    let Some(dir) = dir.map(Path::new) else {
        return;
    };
    let parent = dir.parent();
    if parent
        .and_then(|p| p.file_name())
        .map(|n| n != ".easytools-tmp")
        .unwrap_or(true)
    {
        return;
    }
    let _ = std::fs::remove_dir_all(dir);
    if let Some(p) = parent {
        let _ = std::fs::remove_dir(p); // fails harmlessly when not empty
    }
}

fn http_error(f: HttpFailure) -> ErrorBody {
    match f {
        HttpFailure::RateLimited(ra) => {
            let mut e = err(ErrorCode::RateLimited, "source answered 429");
            e.retry_after_ms = ra.map(|d| d.as_millis() as u64);
            e
        }
        HttpFailure::Forbidden(s) => err(ErrorCode::SourceForbidden, format!("HTTP {s}")),
        HttpFailure::NotFound(s) | HttpFailure::Server(s) | HttpFailure::Unsupported(s) => {
            err(ErrorCode::SourceUnavailable, format!("HTTP {s}"))
        }
        HttpFailure::Network(m) => err(ErrorCode::NetworkLost, m),
        HttpFailure::Blocked(m) => err(ErrorCode::UnsafeUrl, format!("blocked {m}")),
    }
}

async fn tool_version(t: Tool, path: &Path) -> Option<String> {
    let arg = match t {
        Tool::Ffmpeg | Tool::Ffprobe => "-version",
        _ => "--version",
    };
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        crate::proc::spawn(path, &[arg.to_string()])
            .ok()?
            .child
            .wait_with_output(),
    )
    .await
    .ok()?
    .ok()?;
    let first = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .to_string();
    Some(first.chars().take(80).collect())
}
