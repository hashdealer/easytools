//! EasyTools protocol v1.
//!
//! One message = one JSON object. Between the browser and the host it is framed by
//! Native Messaging (u32 little-endian length + UTF-8 JSON); between the host and the
//! engine the same framing is used over a per-user local socket / named pipe.
//!
//! TypeScript types in `packages/protocol/src/generated` are produced from these
//! definitions by `cargo test -p easytools-protocol` (ts-rs), so both sides share one
//! source of truth. Shared fixtures in `packages/protocol/fixtures` are checked by Rust
//! and TypeScript tests.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

pub mod frame;
pub mod local;

/// Current protocol version spoken by this build.
pub const PROTOCOL_VERSION: u32 = 1;
/// Oldest client protocol version this engine still accepts.
pub const MIN_PROTOCOL_VERSION: u32 = 1;
/// Largest message accepted from a client (browser → host → engine).
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
/// Largest message sent to the browser (Chrome rejects host messages above 1 MiB).
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// Maximum page size for list commands.
pub const MAX_PAGE: u32 = 100;
/// Maximum job.changed events per job per second.
pub const MAX_EVENTS_PER_JOB_PER_SEC: u32 = 4;

// ───────────────────────────── envelope ─────────────────────────────

/// A request as it appears on the wire, before the command is validated.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct RawRequest {
    pub v: u32,
    pub id: String,
    pub op: String,
    #[serde(default)]
    #[ts(type = "unknown")]
    pub data: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Response {
    pub v: u32,
    pub id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "unknown")]
    pub data: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<ErrorBody>,
}

impl Response {
    pub fn ok(id: impl Into<String>, data: impl Serialize) -> Self {
        Response {
            v: PROTOCOL_VERSION,
            id: id.into(),
            ok: true,
            data: Some(serde_json::to_value(data).unwrap_or(Value::Null)),
            error: None,
        }
    }
    pub fn err(id: impl Into<String>, error: ErrorBody) -> Self {
        Response {
            v: PROTOCOL_VERSION,
            id: id.into(),
            ok: false,
            data: None,
            error: Some(error),
        }
    }
}

/// Unsolicited message from the engine.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data")]
#[ts(export)]
#[allow(clippy::large_enum_variant)] // events are built once and serialised immediately
pub enum EventKind {
    #[serde(rename = "job.changed")]
    JobChanged(JobSnapshot),
    #[serde(rename = "engine.stopping")]
    EngineStopping(StoppingInfo),
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Event {
    pub v: u32,
    #[serde(flatten)]
    pub kind: EventKind,
}

impl Event {
    pub fn new(kind: EventKind) -> Self {
        Event {
            v: PROTOCOL_VERSION,
            kind,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StoppingInfo {
    /// "idle" | "update" | "shutdown"
    pub reason: String,
}

// ───────────────────────────── errors ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[ts(export)]
pub enum ErrorCode {
    /// Client side only: Native Messaging host is not registered.
    EngineMissing,
    VersionIncompatible,
    BadRequest,
    PayloadTooLarge,
    Forbidden,
    NotFound,
    UnsafeUrl,
    SourceUnavailable,
    SourceForbidden,
    SourceChanged,
    SourceExpired,
    RateLimited,
    DiskFull,
    NetworkLost,
    CodecUnsupported,
    FolderAccess,
    UpdateFailed,
    UnsupportedAction,
    Cancelled,
    Interrupted,
    Busy,
    Internal,
}

/// What the user can do about an error. The extension maps it to a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ErrorAction {
    Retry,
    Install,
    Update,
    ChooseFolder,
    FreeDisk,
    CheckLink,
    Wait,
    ReenterLink,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ErrorBody {
    pub code: ErrorCode,
    /// Short technical message without secrets. User-facing text comes from the
    /// extension dictionary keyed by `code`.
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub action: Option<ErrorAction>,
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub retry_after_ms: Option<u64>,
}

impl ErrorBody {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        let (retryable, action) = default_policy(code);
        ErrorBody {
            code,
            message: message.into(),
            action,
            retryable,
            retry_after_ms: None,
        }
    }
}

/// Default retryability and suggested action for each code.
pub fn default_policy(code: ErrorCode) -> (bool, Option<ErrorAction>) {
    use ErrorAction as A;
    use ErrorCode as C;
    match code {
        C::EngineMissing => (false, Some(A::Install)),
        C::VersionIncompatible => (false, Some(A::Update)),
        C::BadRequest | C::PayloadTooLarge | C::Forbidden | C::NotFound => (false, None),
        C::UnsafeUrl => (false, Some(A::CheckLink)),
        C::SourceUnavailable => (true, Some(A::CheckLink)),
        C::SourceForbidden => (false, Some(A::CheckLink)),
        C::SourceChanged => (true, Some(A::Retry)),
        C::SourceExpired => (false, Some(A::ReenterLink)),
        C::RateLimited => (true, Some(A::Wait)),
        C::DiskFull => (true, Some(A::FreeDisk)),
        C::NetworkLost => (true, Some(A::Retry)),
        C::CodecUnsupported => (false, None),
        C::FolderAccess => (true, Some(A::ChooseFolder)),
        C::UpdateFailed => (true, Some(A::Retry)),
        C::UnsupportedAction => (false, None),
        C::Cancelled => (true, Some(A::Retry)),
        C::Interrupted => (true, Some(A::Retry)),
        C::Busy => (true, Some(A::Wait)),
        C::Internal => (true, Some(A::Retry)),
    }
}

// ───────────────────────────── commands ─────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Sent by the host (never by the browser) right after connecting to the engine.
    Attach(AttachRequest),
    Hello(HelloRequest),
    SourceInspect(InspectRequest),
    SourcePickFile,
    OutputPickFolder,
    JobCreate(JobCreateRequest),
    JobList(JobListRequest),
    JobGet(JobRef),
    JobPause(JobRef),
    JobResume(JobRef),
    JobCancel(JobRef),
    JobRetry(JobRef),
    JobPriority(JobPriorityRequest),
    ResultReveal(JobRef),
    HistoryClear(HistoryClearRequest),
    SettingsGet,
    SettingsUpdate(SettingsPatch),
    UpdatesCheck,
    UpdatesApply,
}

/// Every operation name accepted on the wire (except the host-internal `_attach`).
pub const OPS: &[&str] = &[
    "hello",
    "source.inspect",
    "source.pickFile",
    "output.pickFolder",
    "job.create",
    "job.list",
    "job.get",
    "job.pause",
    "job.resume",
    "job.cancel",
    "job.retry",
    "job.priority",
    "result.reveal",
    "history.clear",
    "settings.get",
    "settings.update",
    "updates.check",
    "updates.apply",
];

#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    pub code: ErrorCode,
    pub message: String,
}

fn typed<T: for<'de> Deserialize<'de>>(data: Value) -> Result<T, ParseError> {
    let data = if data.is_null() {
        Value::Object(Default::default())
    } else {
        data
    };
    serde_json::from_value(data).map_err(|e| ParseError {
        code: ErrorCode::BadRequest,
        message: format!("invalid data: {e}"),
    })
}

fn empty(data: &Value) -> Result<(), ParseError> {
    match data {
        Value::Null => Ok(()),
        Value::Object(m) if m.is_empty() => Ok(()),
        _ => Err(ParseError {
            code: ErrorCode::BadRequest,
            message: "this op takes no data".into(),
        }),
    }
}

impl Command {
    /// Validate envelope + op + data. `from_host` permits the host-internal ops.
    pub fn parse(raw: &RawRequest, from_host: bool) -> Result<Command, ParseError> {
        if raw.v < MIN_PROTOCOL_VERSION || raw.v > PROTOCOL_VERSION {
            return Err(ParseError {
                code: ErrorCode::VersionIncompatible,
                message: format!(
                    "protocol {} not supported (engine supports {}..={})",
                    raw.v, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION
                ),
            });
        }
        if raw.id.is_empty() || raw.id.len() > 64 {
            return Err(ParseError {
                code: ErrorCode::BadRequest,
                message: "id must be 1..64 chars".into(),
            });
        }
        let d = raw.data.clone();
        Ok(match raw.op.as_str() {
            "_attach" if from_host => Command::Attach(typed(d)?),
            "hello" => Command::Hello(typed(d)?),
            "source.inspect" => Command::SourceInspect(typed(d)?),
            "source.pickFile" => {
                empty(&d)?;
                Command::SourcePickFile
            }
            "output.pickFolder" => {
                empty(&d)?;
                Command::OutputPickFolder
            }
            "job.create" => Command::JobCreate(typed(d)?),
            "job.list" => Command::JobList(typed(d)?),
            "job.get" => Command::JobGet(typed(d)?),
            "job.pause" => Command::JobPause(typed(d)?),
            "job.resume" => Command::JobResume(typed(d)?),
            "job.cancel" => Command::JobCancel(typed(d)?),
            "job.retry" => Command::JobRetry(typed(d)?),
            "job.priority" => Command::JobPriority(typed(d)?),
            "result.reveal" => Command::ResultReveal(typed(d)?),
            "history.clear" => Command::HistoryClear(typed(d)?),
            "settings.get" => {
                empty(&d)?;
                Command::SettingsGet
            }
            "settings.update" => Command::SettingsUpdate(typed(d)?),
            "updates.check" => {
                empty(&d)?;
                Command::UpdatesCheck
            }
            "updates.apply" => {
                empty(&d)?;
                Command::UpdatesApply
            }
            other => {
                return Err(ParseError {
                    code: ErrorCode::BadRequest,
                    message: format!(
                        "unknown op {:?}",
                        other.chars().take(40).collect::<String>()
                    ),
                });
            }
        })
    }
}

/// Which browser family the host was launched by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum BrowserFamily {
    Chromium,
    Firefox,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct AttachRequest {
    pub browser: BrowserFamily,
    /// Verified caller: `chrome-extension://<id>/` or a Gecko ID.
    pub extension_id: String,
    pub host_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct HelloRequest {
    /// Highest protocol version the client speaks.
    pub protocol: u32,
    pub extension_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HelloResponse {
    pub protocol: u32,
    pub min_protocol: u32,
    pub engine_version: String,
    pub platform: String,
    pub components: Vec<ComponentInfo>,
    /// True until the first client acknowledges that Chrome and Firefox share one queue.
    pub first_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ComponentInfo {
    pub name: String,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub available: bool,
}

/// Answer to `updates.check` / `updates.apply`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UpdateStatus {
    pub state: UpdateState,
    /// Version installed by the installer (the running engine's version folder).
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<String>,
    /// Newer verified version, downloaded or applied.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available: Option<String>,
    /// Unix seconds of the last successful check.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check: Option<u64>,
    /// Technical detail for `failed` (no secrets, no URLs with parameters).
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum UpdateState {
    /// Development build or not installed by the installer: updates come from git.
    Unsupported,
    UpToDate,
    Checking,
    Downloading,
    /// Downloaded and verified; switched to when no job is running.
    Ready,
    /// Active from the next engine start.
    Applied,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct InspectRequest {
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SourceKind {
    /// Plain HTTP(S) file.
    Direct,
    /// Page handled by yt-dlp.
    Page,
    /// Local file picked through the engine's system dialog.
    Local,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SourceInfo {
    pub source_id: String,
    pub kind: SourceKind,
    pub title: String,
    pub file_name: String,
    /// Host name only, never the full URL (it can carry signed parameters).
    pub host: String,
    #[ts(optional, type = "number")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// True when `size_bytes` is an estimate (shown with ≈).
    pub size_estimated: bool,
    pub range_supported: bool,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_sec: Option<f64>,
    /// Downloader the engine plans to use: "aria2c" or "native".
    pub downloader: String,
    pub presets: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct JobCreateRequest {
    /// Client-generated UUID. Repeating job.create with the same key returns the same job.
    pub request_key: String,
    pub source_id: String,
    pub preset: String,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct JobCreateResponse {
    pub job_id: String,
    pub state: JobState,
    /// False when an existing job was returned for a repeated request key.
    pub created: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ListScope {
    #[default]
    All,
    Active,
    History,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct JobListRequest {
    #[serde(default)]
    #[ts(optional)]
    pub scope: Option<ListScope>,
    #[serde(default)]
    #[ts(optional)]
    pub cursor: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub limit: Option<u32>,
    #[serde(default)]
    #[ts(optional)]
    pub query: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct JobListResponse {
    pub items: Vec<JobSnapshot>,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct JobRef {
    pub job_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct JobPriorityRequest {
    pub job_id: String,
    /// Higher runs first. Clamped to -10..=10.
    pub priority: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct HistoryClearRequest {
    /// Remove one record; when absent, all finished records are removed.
    /// Result files on disk are never deleted.
    #[serde(default)]
    #[ts(optional)]
    pub job_id: Option<String>,
}

// ───────────────────────────── jobs ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum JobState {
    Queued,
    Inspecting,
    Downloading,
    Paused,
    Merging,
    Converting,
    Verifying,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl JobState {
    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Inspecting => "inspecting",
            JobState::Downloading => "downloading",
            JobState::Paused => "paused",
            JobState::Merging => "merging",
            JobState::Converting => "converting",
            JobState::Verifying => "verifying",
            JobState::Completed => "completed",
            JobState::Failed => "failed",
            JobState::Cancelled => "cancelled",
            JobState::Interrupted => "interrupted",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "queued" => JobState::Queued,
            "inspecting" => JobState::Inspecting,
            "downloading" => JobState::Downloading,
            "paused" => JobState::Paused,
            "merging" => JobState::Merging,
            "converting" => JobState::Converting,
            "verifying" => JobState::Verifying,
            "completed" => JobState::Completed,
            "failed" => JobState::Failed,
            "cancelled" => JobState::Cancelled,
            "interrupted" => JobState::Interrupted,
            _ => return None,
        })
    }
    /// A process is (or should be) working on the job right now.
    pub fn is_running(self) -> bool {
        matches!(
            self,
            JobState::Inspecting
                | JobState::Downloading
                | JobState::Merging
                | JobState::Converting
                | JobState::Verifying
        )
    }
    pub fn is_final(self) -> bool {
        matches!(
            self,
            JobState::Completed | JobState::Failed | JobState::Cancelled
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum JobAction {
    Pause,
    Resume,
    Cancel,
    Retry,
    Reveal,
    Remove,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct JobSnapshot {
    pub job_id: String,
    /// Increases on every change of this job; clients drop older snapshots.
    #[ts(type = "number")]
    pub revision: u64,
    pub state: JobState,
    /// Free-form stage inside the state: "probe", "aria2c", "native", "pass1", "pass2", "sha256", "publish".
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    pub title: String,
    pub file_name: String,
    pub host: String,
    pub preset: String,
    pub priority: i32,
    #[ts(optional, type = "number")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes_done: Option<u64>,
    #[ts(optional, type = "number")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes_total: Option<u64>,
    #[ts(optional, type = "number")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_bps: Option<u64>,
    #[ts(optional, type = "number")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eta_sec: Option<u64>,
    /// 0..1, absent when unknown.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f64>,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connections: Option<u32>,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloader: Option<String>,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_path: Option<String>,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
    pub actions: Vec<JobAction>,
    /// Why pause is not offered (e.g. the source has no Range support).
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_unavailable: Option<String>,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    #[ts(optional, type = "number")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
}

// ───────────────────────────── settings ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Settings {
    pub download_dir: String,
    pub max_downloads: u32,
    pub max_conversions: u32,
    pub max_connections_per_file: u32,
    pub max_connections_per_host: u32,
    pub fragments_per_job: u32,
    pub max_retries: u32,
    /// Total speed limit in bytes per second; 0 = unlimited.
    #[ts(type = "number")]
    pub speed_limit_bps: u64,
    /// "auto" | "cpu" | "nvenc" | "amf" | "qsv" | "videotoolbox"
    pub hw_accel: String,
    pub updates_enabled: bool,
    pub shared_queue_acknowledged: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct SettingsPatch {
    #[serde(default)]
    #[ts(optional)]
    pub max_downloads: Option<u32>,
    #[serde(default)]
    #[ts(optional)]
    pub max_conversions: Option<u32>,
    #[serde(default)]
    #[ts(optional)]
    pub max_connections_per_file: Option<u32>,
    #[serde(default)]
    #[ts(optional)]
    pub max_connections_per_host: Option<u32>,
    #[serde(default)]
    #[ts(optional)]
    pub fragments_per_job: Option<u32>,
    #[serde(default)]
    #[ts(optional)]
    pub max_retries: Option<u32>,
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub speed_limit_bps: Option<u64>,
    #[serde(default)]
    #[ts(optional)]
    pub hw_accel: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub updates_enabled: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub shared_queue_acknowledged: Option<bool>,
}

#[cfg(test)]
mod tests;
