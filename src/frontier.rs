//! URL Frontier: SQLite uzerinde oncelik kuyrugu.
//! Response body / HTML asla saklanmaz; yalnizca kucuk metadata.

use crate::db::{unix_now, Db};
use crate::models::{FrontierItem, PushItem};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;

#[derive(Debug, Clone, Serialize, Default)]
pub struct FrontierCounts {
    pub total: i64,
    pub pending: i64,
    pub active: i64,
    pub done: i64,
    pub error: i64,
    pub rejected: i64,
    pub duplicates: i64,
    pub robots_blocked: i64,
    pub low_relevance: i64,
    pub capped: i64,
}

/// URL'leri frontier'a ekle (dedupe + cross-crawl devralma).
/// Donus degeri: bu crawl icin yeni kullanilabilir hale gelen URL sayisi.
///
/// Iki adim:
///   1) INSERT OR IGNORE — url benzersiz: ayni crawl icinde dedupe
///      (link keşfi aynı URL'i tekrar önerirse durum bozulmaz)
///   2) Devralma — URL onceki bir crawl'a aitse (crawl_id farkli), satir
///      YENI crawl'a aktarilir ve 'pending' yapilir. Boylece ayni sorguyla
///      ikinci kez crawl baslatildiginda ("Samsun'daki dönerciler" x2)
///      frontier bos kalmaz; onceki crawl'in bitmis/eksik URL'leri yeni
///      is icin yeniden degerlendirilir. Ayni crawl_id icin resume semasi
///      degismez: 'done' URL'ler yeniden taranmaz.
pub fn push_many(db: &Db, items: &[PushItem]) -> usize {
    if items.is_empty() {
        return 0;
    }
    let mut conn = db.conn();
    let tx = conn.transaction().unwrap();
    let now = unix_now();
    let mut inserted = 0usize;
    for it in items {
        let res = tx.execute(
            "INSERT OR IGNORE INTO frontier
             (url, domain, priority, depth, status, first_seen, crawl_id, source, geo_lat, geo_lon, referrer)
             VALUES (?1, ?2, ?3, ?4, 'pending', ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                it.url,
                it.domain,
                it.priority,
                it.depth as i64,
                now,
                it.crawl_id,
                it.source,
                it.geo_lat,
                it.geo_lon,
                it.referrer
            ],
        );
        if let Ok(n) = res {
            if n > 0 {
                inserted += n;
                continue; // yeni satir eklendi, devralma gerekmez
            }
        }
        // Satir zaten var: baska bir crawl'a mi ait? -> devral
        let took = tx.execute(
            "UPDATE frontier
             SET crawl_id = ?2, status = 'pending',
                 priority = MAX(priority, ?3), depth = MIN(depth, ?4),
                 geo_lat = COALESCE(?5, geo_lat), geo_lon = COALESCE(?6, geo_lon),
                 referrer = COALESCE(?7, referrer)
             WHERE url = ?1 AND crawl_id != ?2",
            params![
                it.url,
                it.crawl_id,
                it.priority,
                it.depth as i64,
                it.geo_lat,
                it.geo_lon,
                it.referrer
            ],
        );
        if let Ok(n) = took {
            inserted += n;
        }
    }
    let _ = tx.commit();
    inserted
}

/// En yuksek oncelikli pending URL'yi cek (atomic: status -> active).
/// next_crawl zamani gelmemis retry ogelerini atlar.
pub fn pop_best(db: &Db, crawl_id: &str) -> Option<FrontierItem> {
    let conn = db.conn();
    conn.query_row(
        "SELECT id, url, domain, priority, depth, retry_count FROM frontier
         WHERE crawl_id = ?1 AND status = 'pending'
           AND (next_crawl IS NULL OR next_crawl <= ?2)
         ORDER BY priority DESC, id ASC LIMIT 1",
        params![crawl_id, unix_now()],
        |row| {
            Ok((
                FrontierItem {
                    id: row.get(0)?,
                    url: row.get(1)?,
                    domain: row.get(2)?,
                    priority: row.get(3)?,
                    depth: row.get::<_, i64>(4)? as usize,
                    retry_count: row.get(5)?,
                },
                false,
            ))
        },
    )
    .optional()
    .unwrap_or(None)
    .and_then(|(item, _)| {
        conn.execute(
            "UPDATE frontier SET status = 'active' WHERE id = ?1 AND status = 'pending'",
            params![item.id],
        )
        .ok()
        .filter(|n| *n > 0)
        .map(|_| item)
    })
}

fn mark(db: &Db, id: i64, status: &str, extra_sql: &str, extra_params: &[&dyn rusqlite::ToSql]) {
    let conn = db.conn();
    let now = unix_now();
    let base = format!(
        "UPDATE frontier SET status = '{status}', last_crawled = ?1 {extra_sql} WHERE id = ?2",
        status = status,
        extra_sql = extra_sql
    );
    let mut all: Vec<&dyn rusqlite::ToSql> = vec![&now, &id];
    all.extend(extra_params.iter());
    let _ = conn.execute(&base, all.as_slice());
}

pub fn mark_done(db: &Db, id: i64, http_status: i64, content_type: &str, content_hash: &str) {
    mark(
        db,
        id,
        "done",
        ", http_status = ?3, content_type = ?4, content_hash = ?5",
        &[&http_status, &content_type, &content_hash],
    );
}

pub fn mark_rejected(db: &Db, id: i64, reason: &str) {
    mark(db, id, "rejected", ", error = ?3", &[&reason]);
}

pub fn mark_error(db: &Db, id: i64, reason: &str) {
    mark(db, id, "error", ", error = ?3", &[&reason]);
}

pub fn mark_duplicate(db: &Db, id: i64) {
    mark(db, id, "duplicate", "", &[]);
}

pub fn mark_robots(db: &Db, id: i64) {
    mark(db, id, "robots_blocked", "", &[]);
}

pub fn mark_low_relevance(db: &Db, id: i64) {
    mark(db, id, "lowrel", "", &[]);
}

/// Domain sayfa sinirina takildi: oge taranmadan kuyruktan cikarildi.
/// Ayni domain'in diger pending URL'leri de (tek tek pop edilip capped
/// isaretlenmek yerine) topluca kapatilir — bkz. cap_domain().
pub fn mark_capped(db: &Db, id: i64) {
    mark(db, id, "capped", ", error = 'domain page limit'", &[]);
}

/// Bir domain'in bu crawl'daki TUM pending ogelerini 'capped' yap.
/// (Domain bütcesi doldugunda frontier'da bosuna yer kaplamasınlar.)
pub fn cap_domain(db: &Db, crawl_id: &str, domain: &str) -> usize {
    let conn = db.conn();
    conn.execute(
        "UPDATE frontier SET status = 'capped', error = 'domain page limit'
         WHERE crawl_id = ?1 AND domain = ?2 AND status = 'pending'",
        params![crawl_id, domain],
    )
    .unwrap_or(0)
}

/// Retry: ogeyi pending'e geri koy, deneme sayisini artir, backoff uygula.
pub fn requeue_for_retry(db: &Db, id: i64, retry_count: i64, backoff_secs: i64) {
    let conn = db.conn();
    let _ = conn.execute(
        "UPDATE frontier SET status = 'pending', retry_count = ?1,
         next_crawl = ?2, priority = MAX(priority - 2.0, 1.0) WHERE id = ?3",
        params![retry_count, unix_now() + backoff_secs, id],
    );
}

/// Bir URL zaten frontier'da mi (herhangi bir durumda)?
pub fn contains_url(db: &Db, url: &str) -> bool {
    let conn = db.conn();
    conn.query_row(
        "SELECT COUNT(*) FROM frontier WHERE url = ?1",
        params![url],
        |r| r.get::<_, i64>(0),
    )
    .map(|c| c > 0)
    .unwrap_or(false)
}

pub fn counts(db: &Db, crawl_id: Option<&str>) -> FrontierCounts {
    let conn = db.conn();
    let (filter, vals): (String, Vec<String>) = match crawl_id {
        Some(cid) => ("WHERE crawl_id = ?1".into(), vec![cid.to_string()]),
        None => (String::new(), vec![]),
    };
    let mut c = FrontierCounts::default();
    let q = |conn: &rusqlite::Connection, status: &str| -> i64 {
        let sql = format!(
            "SELECT COUNT(*) FROM frontier {filter} AND status = '{status}'",
            filter = if filter.is_empty() {
                "WHERE 1=1".to_string()
            } else {
                filter.clone()
            },
            status = status
        );
        conn.query_row(&sql, rusqlite::params_from_iter(vals.iter()), |r| r.get(0))
            .unwrap_or(0)
    };
    c.pending = q(&conn, "pending");
    c.active = q(&conn, "active");
    c.done = q(&conn, "done");
    c.error = q(&conn, "error");
    c.rejected = q(&conn, "rejected");
    c.duplicates = q(&conn, "duplicate");
    c.robots_blocked = q(&conn, "robots_blocked");
    c.low_relevance = q(&conn, "lowrel");
    c.capped = q(&conn, "capped");
    let sql = format!(
        "SELECT COUNT(*) FROM frontier {filter}",
        filter = if filter.is_empty() {
            String::new()
        } else {
            filter.clone()
        }
    );
    c.total = conn
        .query_row(&sql, rusqlite::params_from_iter(vals.iter()), |r| r.get(0))
        .unwrap_or(0);
    c
}

/// En yuksek oncelikli bekleyen URL'ler (dashboard "TOP PRIORITY").
pub fn top_priority(db: &Db, crawl_id: Option<&str>, limit: i64) -> Vec<(String, String, f64)> {
    let conn = db.conn();
    let sql = match crawl_id {
        Some(cid) => {
            "SELECT url, domain, priority FROM frontier WHERE crawl_id = ?1 AND status = 'pending'
             ORDER BY priority DESC, id ASC LIMIT ?2"
        }
        None => {
            "SELECT url, domain, priority FROM frontier WHERE status = 'pending'
             ORDER BY priority DESC, id ASC LIMIT ?2"
        }
    };
    let mut stmt = conn.prepare(sql).unwrap();
    let map = |row: &rusqlite::Row| -> rusqlite::Result<(String, String, f64)> {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    };
    let rows = match crawl_id {
        Some(cid) => stmt
            .query_map(params![cid, limit], map)
            .map(|r| r.filter_map(|x| x.ok()).collect()),
        None => stmt
            .query_map(params![limit], map)
            .map(|r| r.filter_map(|x| x.ok()).collect()),
    };
    rows.unwrap_or_default()
}

/// Son kesfedilen URL'ler.
pub fn recent_discovered(db: &Db, limit: i64) -> Vec<(String, String, String)> {
    let conn = db.conn();
    let mut stmt = conn
        .prepare("SELECT url, domain, ts FROM (SELECT url, domain, datetime(first_seen, 'unixepoch') AS ts FROM frontier ORDER BY id DESC LIMIT ?1)")
        .unwrap();
    let rows = stmt
        .query_map(params![limit], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map(|r| r.filter_map(|x| x.ok()).collect());
    rows.unwrap_or_default()
}

/// Domain aktivite ozeti.
pub fn domain_activity(db: &Db, limit: i64) -> Vec<(String, i64, i64, i64)> {
    let conn = db.conn();
    let mut stmt = conn
        .prepare(
            "SELECT domain,
                    SUM(CASE WHEN status IN ('done','duplicate') THEN 1 ELSE 0 END) as crawled,
                    SUM(CASE WHEN status = 'rejected' THEN 1 ELSE 0 END) as rejected,
                    COUNT(*) as total
             FROM frontier GROUP BY domain ORDER BY crawled DESC, total DESC LIMIT ?1",
        )
        .unwrap();
    let rows = stmt
        .query_map(params![limit], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .map(|r| r.filter_map(|x| x.ok()).collect());
    rows.unwrap_or_default()
}

/// Reddedilen ogeler (dashboard "REDDEDILENLER").
pub fn rejected_items(db: &Db, limit: i64) -> Vec<(String, String, String)> {
    let conn = db.conn();
    let mut stmt = conn
        .prepare(
            "SELECT url, COALESCE(content_type, ''), COALESCE(error, '') FROM frontier
             WHERE status = 'rejected' ORDER BY id DESC LIMIT ?1",
        )
        .unwrap();
    let rows = stmt
        .query_map(params![limit], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map(|r| r.filter_map(|x| x.ok()).collect());
    rows.unwrap_or_default()
}
