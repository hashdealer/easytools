//! SQLite storage: jobs, sources, settings. Migrations are tracked with `PRAGMA user_version`.

use std::path::Path;

use easytools_protocol::{ErrorBody, JobState, Settings};
use rusqlite::{Connection, OptionalExtension, Row, params};

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

const MIGRATIONS: &[&str] = &[
    // 1: initial schema
    r#"
    CREATE TABLE sources (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        kind TEXT NOT NULL,
        url TEXT NOT NULL,
        info TEXT NOT NULL,
        created_at INTEGER NOT NULL
    );
    CREATE TABLE jobs (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        request_key TEXT NOT NULL UNIQUE,
        kind TEXT NOT NULL,
        state TEXT NOT NULL,
        stage TEXT,
        url TEXT,
        host TEXT NOT NULL,
        title TEXT NOT NULL,
        file_name TEXT NOT NULL,
        preset TEXT NOT NULL,
        params TEXT NOT NULL DEFAULT '{}',
        target_dir TEXT NOT NULL,
        temp_dir TEXT,
        result_path TEXT,
        sha256 TEXT,
        bytes_done INTEGER,
        bytes_total INTEGER,
        range_supported INTEGER NOT NULL DEFAULT 0,
        etag TEXT,
        last_modified TEXT,
        downloader TEXT,
        connections INTEGER,
        priority INTEGER NOT NULL DEFAULT 0,
        attempts INTEGER NOT NULL DEFAULT 0,
        error TEXT,
        revision INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL,
        finished_at INTEGER,
        hidden INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX jobs_state ON jobs(state);
    CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    "#,
];

pub struct Db {
    conn: Connection,
}

#[derive(Debug, Clone)]
pub struct JobRow {
    pub id: i64,
    #[allow(dead_code)] // read by stage 2 (page sources)
    pub request_key: String,
    #[allow(dead_code)] // "direct" only in stage 1
    pub kind: String,
    pub state: JobState,
    pub stage: Option<String>,
    pub url: Option<String>,
    pub host: String,
    pub title: String,
    pub file_name: String,
    pub preset: String,
    pub target_dir: String,
    pub temp_dir: Option<String>,
    pub result_path: Option<String>,
    pub sha256: Option<String>,
    pub bytes_done: Option<u64>,
    pub bytes_total: Option<u64>,
    pub range_supported: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub downloader: Option<String>,
    pub connections: Option<u32>,
    pub priority: i32,
    pub attempts: u32,
    pub error: Option<ErrorBody>,
    #[allow(dead_code)] // snapshots use a fresh revision; kept for diagnostics
    pub revision: u64,
    pub created_at: i64,
    pub updated_at: i64,
    pub finished_at: Option<i64>,
}

pub fn job_id(id: i64) -> String {
    format!("j{id}")
}

pub fn parse_job_id(s: &str) -> Option<i64> {
    s.strip_prefix('j')?.parse().ok().filter(|n: &i64| *n > 0)
}

pub fn source_id(id: i64) -> String {
    format!("s{id}")
}

pub fn parse_source_id(s: &str) -> Option<i64> {
    s.strip_prefix('s')?.parse().ok().filter(|n: &i64| *n > 0)
}

const JOB_COLS: &str = "id, request_key, kind, state, stage, url, host, title, file_name, preset, target_dir, temp_dir, \
    result_path, sha256, bytes_done, bytes_total, range_supported, etag, last_modified, downloader, connections, \
    priority, attempts, error, revision, created_at, updated_at, finished_at";

fn row_to_job(r: &Row<'_>) -> rusqlite::Result<JobRow> {
    let state: String = r.get(3)?;
    let error: Option<String> = r.get(23)?;
    Ok(JobRow {
        id: r.get(0)?,
        request_key: r.get(1)?,
        kind: r.get(2)?,
        state: JobState::parse(&state).unwrap_or(JobState::Failed),
        stage: r.get(4)?,
        url: r.get(5)?,
        host: r.get(6)?,
        title: r.get(7)?,
        file_name: r.get(8)?,
        preset: r.get(9)?,
        target_dir: r.get(10)?,
        temp_dir: r.get(11)?,
        result_path: r.get(12)?,
        sha256: r.get(13)?,
        bytes_done: r.get::<_, Option<i64>>(14)?.map(|v| v as u64),
        bytes_total: r.get::<_, Option<i64>>(15)?.map(|v| v as u64),
        range_supported: r.get::<_, i64>(16)? != 0,
        etag: r.get(17)?,
        last_modified: r.get(18)?,
        downloader: r.get(19)?,
        connections: r.get::<_, Option<i64>>(20)?.map(|v| v as u32),
        priority: r.get(21)?,
        attempts: r.get::<_, i64>(22)? as u32,
        error: error.and_then(|e| serde_json::from_str(&e).ok()),
        revision: r.get::<_, i64>(24)? as u64,
        created_at: r.get(25)?,
        updated_at: r.get(26)?,
        finished_at: r.get(27)?,
    })
}

#[derive(Debug, Clone)]
pub struct NewJob<'a> {
    pub request_key: &'a str,
    pub kind: &'a str,
    pub url: &'a str,
    pub host: &'a str,
    pub title: &'a str,
    pub file_name: &'a str,
    pub preset: &'a str,
    pub params: &'a str,
    pub target_dir: &'a str,
    pub bytes_total: Option<u64>,
    pub range_supported: bool,
    pub etag: Option<&'a str>,
    pub last_modified: Option<&'a str>,
    pub revision: u64,
}

/// Fields a runner may change. `None` leaves the column untouched.
#[derive(Debug, Default, Clone)]
pub struct JobUpdate {
    pub state: Option<JobState>,
    pub stage: Option<Option<String>>,
    pub url: Option<Option<String>>,
    pub temp_dir: Option<Option<String>>,
    pub result_path: Option<Option<String>>,
    pub file_name: Option<String>,
    pub sha256: Option<Option<String>>,
    pub bytes_done: Option<Option<u64>>,
    pub bytes_total: Option<Option<u64>>,
    pub range_supported: Option<bool>,
    pub etag: Option<Option<String>>,
    pub last_modified: Option<Option<String>>,
    pub downloader: Option<Option<String>>,
    pub connections: Option<Option<u32>>,
    pub priority: Option<i32>,
    pub attempts: Option<u32>,
    pub error: Option<Option<ErrorBody>>,
    pub finished_at: Option<Option<i64>>,
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Db> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let mut db = Db { conn };
        db.migrate()?;
        Ok(db)
    }

    #[cfg(test)]
    pub fn memory() -> Db {
        let mut db = Db {
            conn: Connection::open_in_memory().unwrap(),
        };
        db.migrate().unwrap();
        db
    }

    fn migrate(&mut self) -> rusqlite::Result<()> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn schema_version(&self) -> i64 {
        self.conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap_or(0)
    }

    // ── sources ──

    pub fn insert_source(&self, kind: &str, url: &str, info: &str) -> rusqlite::Result<i64> {
        self.conn.execute(
            "INSERT INTO sources(kind, url, info, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![kind, url, info, now_ms()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn get_source(&self, id: i64) -> rusqlite::Result<Option<(String, String, String)>> {
        self.conn
            .query_row(
                "SELECT kind, url, info FROM sources WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
    }

    /// Sources carry full URLs (possibly signed); keep them for a day at most.
    pub fn purge_sources(&self, older_than_ms: i64) -> rusqlite::Result<usize> {
        self.conn.execute(
            "DELETE FROM sources WHERE created_at < ?1",
            [now_ms() - older_than_ms],
        )
    }

    // ── jobs ──

    pub fn find_by_request_key(&self, key: &str) -> rusqlite::Result<Option<JobRow>> {
        self.conn
            .query_row(
                &format!("SELECT {JOB_COLS} FROM jobs WHERE request_key = ?1"),
                [key],
                row_to_job,
            )
            .optional()
    }

    pub fn insert_job(&self, j: &NewJob<'_>) -> rusqlite::Result<i64> {
        let t = now_ms();
        self.conn.execute(
            "INSERT INTO jobs(request_key, kind, state, url, host, title, file_name, preset, params, target_dir, \
             bytes_total, range_supported, etag, last_modified, revision, created_at, updated_at) \
             VALUES (?1, ?2, 'queued', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15)",
            params![
                j.request_key,
                j.kind,
                j.url,
                j.host,
                j.title,
                j.file_name,
                j.preset,
                j.params,
                j.target_dir,
                j.bytes_total.map(|v| v as i64),
                j.range_supported as i64,
                j.etag,
                j.last_modified,
                j.revision as i64,
                t
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn get_job(&self, id: i64) -> rusqlite::Result<Option<JobRow>> {
        self.conn
            .query_row(
                &format!("SELECT {JOB_COLS} FROM jobs WHERE id = ?1 AND hidden = 0"),
                [id],
                row_to_job,
            )
            .optional()
    }

    pub fn update_job(&self, id: i64, u: &JobUpdate, revision: u64) -> rusqlite::Result<()> {
        let mut sets: Vec<String> = vec![
            "updated_at = ?".into(),
            "revision = MAX(revision, ?)".into(),
        ];
        let mut vals: Vec<rusqlite::types::Value> = vec![now_ms().into(), (revision as i64).into()];
        macro_rules! set {
            ($field:ident, $col:literal, $conv:expr) => {
                if let Some(v) = &u.$field {
                    sets.push(concat!($col, " = ?").into());
                    vals.push($conv(v));
                }
            };
        }
        use rusqlite::types::Value as V;
        let opt_s = |v: &Option<String>| v.clone().map(V::Text).unwrap_or(V::Null);
        let opt_u = |v: &Option<u64>| v.map(|x| V::Integer(x as i64)).unwrap_or(V::Null);
        set!(state, "state", |v: &JobState| V::Text(v.as_str().into()));
        set!(stage, "stage", opt_s);
        set!(url, "url", opt_s);
        set!(temp_dir, "temp_dir", opt_s);
        set!(result_path, "result_path", opt_s);
        set!(file_name, "file_name", |v: &String| V::Text(v.clone()));
        set!(sha256, "sha256", opt_s);
        set!(bytes_done, "bytes_done", opt_u);
        set!(bytes_total, "bytes_total", opt_u);
        set!(range_supported, "range_supported", |v: &bool| V::Integer(
            *v as i64
        ));
        set!(etag, "etag", opt_s);
        set!(last_modified, "last_modified", opt_s);
        set!(downloader, "downloader", opt_s);
        set!(connections, "connections", |v: &Option<u32>| v
            .map(|x| V::Integer(x as i64))
            .unwrap_or(V::Null));
        set!(priority, "priority", |v: &i32| V::Integer(*v as i64));
        set!(attempts, "attempts", |v: &u32| V::Integer(*v as i64));
        set!(error, "error", |v: &Option<ErrorBody>| v
            .as_ref()
            .map(|e| V::Text(serde_json::to_string(e).unwrap_or_default()))
            .unwrap_or(V::Null));
        set!(finished_at, "finished_at", |v: &Option<i64>| v
            .map(V::Integer)
            .unwrap_or(V::Null));
        vals.push(id.into());
        let sql = format!("UPDATE jobs SET {} WHERE id = ?", sets.join(", "));
        self.conn.execute(&sql, rusqlite::params_from_iter(vals))?;
        Ok(())
    }

    /// Jobs ordered newest first; `cursor` is the last id of the previous page.
    pub fn list_jobs(
        &self,
        states: Option<&[JobState]>,
        query: Option<&str>,
        cursor: Option<i64>,
        limit: u32,
    ) -> rusqlite::Result<Vec<JobRow>> {
        let mut sql = format!("SELECT {JOB_COLS} FROM jobs WHERE hidden = 0");
        let mut vals: Vec<rusqlite::types::Value> = vec![];
        if let Some(states) = states {
            let marks = vec!["?"; states.len()].join(",");
            sql += &format!(" AND state IN ({marks})");
            vals.extend(
                states
                    .iter()
                    .map(|s| rusqlite::types::Value::Text(s.as_str().into())),
            );
        }
        if let Some(q) = query.filter(|q| !q.is_empty()) {
            sql += " AND (title LIKE ? ESCAPE '\\' OR file_name LIKE ? ESCAPE '\\' OR host LIKE ? ESCAPE '\\')";
            let like = format!(
                "%{}%",
                q.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            );
            vals.extend([like.clone().into(), like.clone().into(), like.into()]);
        }
        if let Some(c) = cursor {
            sql += " AND id < ?";
            vals.push(c.into());
        }
        sql += " ORDER BY id DESC LIMIT ?";
        vals.push((limit as i64).into());
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(vals), row_to_job)?;
        rows.collect()
    }

    /// Queued jobs in run order.
    pub fn queued(&self) -> rusqlite::Result<Vec<JobRow>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {JOB_COLS} FROM jobs WHERE state = 'queued' AND hidden = 0 ORDER BY priority DESC, id ASC"))?;
        let rows = stmt.query_map([], row_to_job)?;
        rows.collect()
    }

    pub fn count_in(&self, states: &[JobState]) -> rusqlite::Result<i64> {
        let marks = vec!["?"; states.len()].join(",");
        self.conn.query_row(
            &format!("SELECT COUNT(*) FROM jobs WHERE hidden = 0 AND state IN ({marks})"),
            rusqlite::params_from_iter(states.iter().map(|s| s.as_str())),
            |r| r.get(0),
        )
    }

    /// Hide finished records. Files on disk are never touched here.
    pub fn hide_history(&self, id: Option<i64>) -> rusqlite::Result<usize> {
        let finished = "state IN ('completed','failed','cancelled','interrupted')";
        match id {
            Some(id) => self.conn.execute(
                &format!("UPDATE jobs SET hidden = 1, url = NULL WHERE id = ?1 AND {finished}"),
                [id],
            ),
            None => self.conn.execute(
                &format!("UPDATE jobs SET hidden = 1, url = NULL WHERE {finished}"),
                [],
            ),
        }
    }

    // ── settings ──

    pub fn load_settings(&self, defaults: Settings) -> Settings {
        let mut v = serde_json::to_value(&defaults).unwrap();
        if let Ok(mut stmt) = self.conn.prepare("SELECT key, value FROM settings")
            && let Ok(rows) =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        {
            for (k, val) in rows.flatten() {
                if v.get(&k).is_some()
                    && let Ok(parsed) = serde_json::from_str(&val)
                {
                    v[k] = parsed;
                }
            }
        }
        serde_json::from_value(v).unwrap_or(defaults)
    }

    pub fn save_settings(&self, s: &Settings) -> rusqlite::Result<()> {
        let v = serde_json::to_value(s).unwrap();
        for (k, val) in v.as_object().unwrap() {
            self.conn.execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![k, val.to_string()],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_job(key: &str) -> NewJob<'_> {
        NewJob {
            request_key: key,
            kind: "direct",
            url: "https://e.org/a.bin",
            host: "e.org",
            title: "a.bin",
            file_name: "a.bin",
            preset: "original",
            params: "{}",
            target_dir: "/tmp",
            bytes_total: Some(10),
            range_supported: true,
            etag: Some("\"x\""),
            last_modified: None,
            revision: 1,
        }
    }

    #[test]
    fn migrations_idempotent_and_versioned() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.sqlite");
        let db = Db::open(&p).unwrap();
        assert_eq!(db.schema_version(), MIGRATIONS.len() as i64);
        drop(db);
        let db = Db::open(&p).unwrap();
        assert_eq!(db.schema_version(), MIGRATIONS.len() as i64);
    }

    #[test]
    fn request_key_unique_and_pages() {
        let db = Db::memory();
        let a = db.insert_job(&new_job("k1")).unwrap();
        assert!(db.insert_job(&new_job("k1")).is_err());
        assert_eq!(db.find_by_request_key("k1").unwrap().unwrap().id, a);
        for i in 2..=5 {
            db.insert_job(&new_job(&format!("k{i}"))).unwrap();
        }
        let p1 = db.list_jobs(None, None, None, 2).unwrap();
        assert_eq!(p1.iter().map(|j| j.id).collect::<Vec<_>>(), vec![5, 4]);
        let p2 = db.list_jobs(None, None, Some(4), 2).unwrap();
        assert_eq!(p2.iter().map(|j| j.id).collect::<Vec<_>>(), vec![3, 2]);
    }

    #[test]
    fn update_and_history_hide() {
        let db = Db::memory();
        let id = db.insert_job(&new_job("k")).unwrap();
        db.update_job(
            id,
            &JobUpdate {
                state: Some(JobState::Completed),
                url: Some(None),
                sha256: Some(Some("ab".into())),
                ..Default::default()
            },
            7,
        )
        .unwrap();
        let j = db.get_job(id).unwrap().unwrap();
        assert_eq!(j.state, JobState::Completed);
        assert_eq!(j.url, None);
        assert_eq!(j.revision, 7);
        assert_eq!(db.hide_history(None).unwrap(), 1);
        assert!(db.get_job(id).unwrap().is_none());
    }

    #[test]
    fn like_query_escaped() {
        let db = Db::memory();
        db.insert_job(&new_job("k")).unwrap();
        assert_eq!(db.list_jobs(None, Some("%"), None, 10).unwrap().len(), 0);
        assert_eq!(db.list_jobs(None, Some("a.b"), None, 10).unwrap().len(), 1);
    }
}
