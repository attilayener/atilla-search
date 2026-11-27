//! SQLite erisim katmani (WAL modlu, cross-process gvenli).
//! Rust daemon yazar; Python API ayni dosyayi okur/yazar.
//! Ileride PostgresMetadataStore'a tasinabilecek moduler yapi.

use anyhow::{Context, Result};
use rusqlite::Connection;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS control (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    desired TEXT NOT NULL DEFAULT 'IDLE',
    actual TEXT NOT NULL DEFAULT 'IDLE',
    updated_at INTEGER NOT NULL
);
INSERT OR IGNORE INTO control (id, desired, actual, updated_at) VALUES (1, 'IDLE', 'IDLE', 0);

CREATE TABLE IF NOT EXISTS crawl_jobs (
    crawl_id TEXT PRIMARY KEY,
    query TEXT NOT NULL,
    interpreted TEXT,
    strategy TEXT,
    status TEXT NOT NULL DEFAULT 'pending',
    max_pages INTEGER NOT NULL DEFAULT 1000,
    started_at INTEGER,
    ended_at INTEGER,
    pages_crawled INTEGER NOT NULL DEFAULT 0,
    pages_indexed INTEGER NOT NULL DEFAULT 0,
    discovered_urls INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS frontier (
    id INTEGER PRIMARY KEY,
    url TEXT NOT NULL UNIQUE,
    domain TEXT NOT NULL,
    priority REAL NOT NULL DEFAULT 0,
    depth INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'pending',
    first_seen INTEGER NOT NULL,
    last_crawled INTEGER,
    next_crawl INTEGER,
    retry_count INTEGER NOT NULL DEFAULT 0,
    content_hash TEXT,
    crawl_id TEXT,
    source TEXT,
    geo_lat REAL,
    geo_lon REAL,
    error TEXT,
    http_status INTEGER,
    content_type TEXT,
    referrer TEXT
);
CREATE INDEX IF NOT EXISTS idx_frontier_pick ON frontier(crawl_id, status, priority DESC);
CREATE INDEX IF NOT EXISTS idx_frontier_domain ON frontier(domain, status);

CREATE TABLE IF NOT EXISTS docs (
    id INTEGER PRIMARY KEY,
    url TEXT NOT NULL UNIQUE,
    canonical_url TEXT,
    domain TEXT,
    title TEXT,
    description TEXT,
    snippet TEXT,
    language TEXT,
    site_type TEXT,
    country TEXT,
    region TEXT,
    city TEXT,
    crawl_date INTEGER,
    last_modified TEXT,
    content_hash TEXT UNIQUE NOT NULL,
    http_status INTEGER,
    content_type TEXT,
    crawl_depth INTEGER,
    relevance_score REAL,
    crawl_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_docs_domain ON docs(domain);

CREATE TABLE IF NOT EXISTS url_doc (
    url TEXT PRIMARY KEY,
    doc_id INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts TEXT NOT NULL,
    type TEXT NOT NULL,
    url TEXT,
    domain TEXT,
    data TEXT
);

CREATE TABLE IF NOT EXISTS stats (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS domains (
    domain TEXT PRIMARY KEY,
    pages INTEGER NOT NULL DEFAULT 0,
    last_crawl INTEGER
);
"#;

/// Thread-safe SQLite sarmalayici. Tum yazarlar (Rust + Python) WAL + busy_timeout
/// kullandigi icin ayni dosya uzerinde guvenle birlikte calisabilirler.
#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("dizin olusturulamadi: {}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("SQLite acilamadi: {}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA_SQL)?;
        migrate(&conn)?;
        Ok(Db(Arc::new(Mutex::new(conn))))
    }

    /// Sadece test icin: semayi olusturmadan ac (yoksa olusturur).
    pub fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().unwrap()
    }
}

/// Mevcut veritabanlarini yeni sema surumune tasir.
///
/// `CREATE TABLE IF NOT EXISTS` yalnizca YENI dosyalar icin calisir; eski
/// bir DB'de tablo zaten varsa yeni kolonlar eklenmez. Bu fonksiyon
/// `pragma table_info` ile eksik kolonlari bulur ve `ALTER TABLE ... ADD
/// COLUMN` ile ekler — boylece kullanicinin indeksi/froontier'i kaybolmaz.
fn migrate(conn: &Connection) -> Result<()> {
    // (tablo, kolon, ALTER DDL) listesi: yeni sema surumleri buraya eklenir.
    let additions: &[(&str, &str, &str)] = &[
        (
            "frontier",
            "referrer",
            "ALTER TABLE frontier ADD COLUMN referrer TEXT",
        ),
    ];
    for (table, column, ddl) in additions {
        let exists: bool = conn
            .prepare(&format!("SELECT 1 FROM pragma_table_info('{}') WHERE name = ?", table))
            .with_context(|| format!("pragma_table_info okunamadi: {table}"))?
            .exists([column])?;
        if !exists {
            conn.execute_batch(ddl)
                .with_context(|| format!("migration basarisiz: {ddl}"))?;
        }
    }
    Ok(())
}

pub fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}
