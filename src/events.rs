//! Canli olay sistemi: olaylar SQLite'a yazilir, FastAPI SSE uzerinden
//! okur. Diskte sinirsiz saklanmaz: max_events_in_memory asilinca
//! eski olaylar otomatik atilir.

use crate::db::{now_rfc3339, unix_now, Db};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod event_type {
    pub const DISCOVERY: &str = "DISCOVERY";
    pub const QUEUE_ADD: &str = "QUEUE_ADD";
    pub const QUEUE_REMOVE: &str = "QUEUE_REMOVE";
    pub const CRAWL_START: &str = "CRAWL_START";
    pub const CRAWL_SUCCESS: &str = "CRAWL_SUCCESS";
    pub const CRAWL_ERROR: &str = "CRAWL_ERROR";
    pub const HTTP_REDIRECT: &str = "HTTP_REDIRECT";
    pub const ROBOTS_ALLOWED: &str = "ROBOTS_ALLOWED";
    pub const ROBOTS_BLOCKED: &str = "ROBOTS_BLOCKED";
    pub const CONTENT_ACCEPTED: &str = "CONTENT_ACCEPTED";
    pub const CONTENT_REJECTED: &str = "CONTENT_REJECTED";
    pub const PARSER_START: &str = "PARSER_START";
    pub const PARSER_DONE: &str = "PARSER_DONE";
    pub const LINK_DISCOVERED: &str = "LINK_DISCOVERED";
    pub const DUPLICATE: &str = "DUPLICATE";
    pub const RELEVANCE_CALCULATED: &str = "RELEVANCE_CALCULATED";
    pub const INDEX_START: &str = "INDEX_START";
    pub const INDEX_DONE: &str = "INDEX_DONE";
    pub const RETRY: &str = "RETRY";
    pub const RATE_LIMIT: &str = "RATE_LIMIT";
    pub const PAUSE: &str = "PAUSE";
    pub const RESUME: &str = "RESUME";
    pub const STOP: &str = "STOP";
    pub const SHUTDOWN: &str = "SHUTDOWN";
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveEvent {
    pub id: i64,
    pub ts: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// Olay yaz (ring-buffer cap'i uygulanir).
pub fn emit(db: &Db, kind: &str, url: Option<&str>, domain: Option<&str>, data: Value) {
    let conn = db.conn();
    let _ = conn.execute(
        "INSERT INTO events (ts, type, url, domain, data) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![now_rfc3339(), kind, url, domain, data.to_string()],
    );
    // Cap: her yazmada degil, aralikla temizle (id % 100 == 0)
    let max_id: i64 = conn
        .query_row("SELECT COALESCE(MAX(id), 0) FROM events", [], |r| r.get(0))
        .unwrap_or(0);
    if max_id % 100 == 0 {
        let _ = conn.execute(
            "DELETE FROM events WHERE id <= (SELECT COALESCE(MAX(id),0) - ?1 FROM events)",
            params![10_000i64],
        );
    }
}

/// Belirli bir olayi kisa yoldan yaz.
pub fn emit_simple(db: &Db, kind: &str, msg: &str) {
    emit(db, kind, None, None, serde_json::json!({ "message": msg }));
}

/// Verilen id'den sonraki olaylari oku (SSE tuketicisi icin).
pub fn read_since(db: &Db, since: i64, limit: i64) -> Vec<LiveEvent> {
    let conn = db.conn();
    let mut stmt = match conn.prepare(
        "SELECT id, ts, type, url, domain, data FROM events WHERE id > ?1 ORDER BY id ASC LIMIT ?2",
    ) {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    let rows = stmt
        .query_map(params![since, limit], |row| {
            Ok(LiveEvent {
                id: row.get(0)?,
                ts: row.get(1)?,
                kind: row.get(2)?,
                url: row.get(3)?,
                domain: row.get(4)?,
                data: row
                    .get::<_, Option<String>>(5)?
                    .and_then(|d| serde_json::from_str(&d).ok()),
            })
        })
        .map(|rows| rows.filter_map(|r| r.ok()).collect::<Vec<_>>());
    rows.unwrap_or_default()
}

/// Olay sayisini cap seviyesine indir (buyuk gecmis birikimini engeller).
pub fn enforce_cap(db: &Db, max_events: u64) {
    let conn = db.conn();
    let _ = conn.execute(
        "DELETE FROM events WHERE id <= (SELECT COALESCE(MAX(id),0) - ?1 FROM events)",
        params![max_events as i64],
    );
    let _ = conn.execute(
        "DELETE FROM events WHERE id < (SELECT COALESCE(MIN(id),0) FROM events) AND id NOT IN (SELECT id FROM events ORDER BY id DESC LIMIT ?1)",
        params![max_events as i64],
    );
    let _ = conn.execute(
        "DELETE FROM events WHERE id NOT IN (SELECT id FROM events ORDER BY id DESC LIMIT ?1)",
        params![max_events as i64],
    );
    let _ = unix_now();
}
