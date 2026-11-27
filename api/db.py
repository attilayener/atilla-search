"""SQLite erisim yardimcilari (Rust daemon ile ayni dosyayi paylasir, WAL)."""

from __future__ import annotations

import json
import sqlite3
import time
from pathlib import Path


SCHEMA_SQL = """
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
"""


def ensure_schema(conn: sqlite3.Connection) -> None:
    """Tablolari olustur (Rust db.rs ile ayni DDL; idempotent).

    Ayrica eski veritabanlarini yeni sema surumune tasir (ALTER TABLE),
    boylece kullanicinin frontier/indeksi kaybolmaz.
    """
    conn.executescript(SCHEMA_SQL)
    # Migration: (tablo, kolon, DDL) — Rust db.rs::migrate ile ayni liste.
    additions = [
        ("frontier", "referrer", "ALTER TABLE frontier ADD COLUMN referrer TEXT"),
    ]
    for table, column, ddl in additions:
        cols = {r[1] for r in conn.execute(f"PRAGMA table_info({table})")}
        if column not in cols:
            conn.execute(ddl)
    conn.commit()


def connect(db_path: str | Path) -> sqlite3.Connection:
    path = Path(db_path)
    path.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(str(path), timeout=10.0)
    conn.row_factory = sqlite3.Row
    conn.execute("PRAGMA journal_mode=WAL")
    conn.execute("PRAGMA busy_timeout=5000")
    conn.execute("PRAGMA synchronous=NORMAL")
    return conn


def db_path_from_config(cfg: dict) -> Path:
    return Path(cfg["data_dir"]) / "atilla.sqlite"


def load_config(config_path: str | Path | None = None) -> dict:
    """TOML yapilandirmayi oku (tomllib, Python 3.11+)."""
    import tomllib

    if config_path is None:
        env = os_getenv("ATILLA_CONFIG")
        if env and Path(env).exists():
            config_path = env
        else:
            default = Path(__file__).resolve().parent.parent / "config" / "default.toml"
            config_path = default
    with open(config_path, "rb") as f:
        return tomllib.load(f)


def os_getenv(name: str) -> str | None:
    import os

    return os.environ.get(name)


# ---------------------------------------------------------------------------
# Control
# ---------------------------------------------------------------------------


def get_control(conn: sqlite3.Connection) -> dict:
    row = conn.execute("SELECT desired, actual, updated_at FROM control WHERE id = 1").fetchone()
    if row is None:
        return {"desired": "IDLE", "actual": "IDLE", "updated_at": 0}
    return dict(row)


def set_control_desired(conn: sqlite3.Connection, desired: str) -> None:
    conn.execute(
        "UPDATE control SET desired = ?, updated_at = ? WHERE id = 1",
        (desired, int(time.time())),
    )
    conn.commit()


# ---------------------------------------------------------------------------
# Crawl jobs
# ---------------------------------------------------------------------------


def create_crawl_job(
    conn: sqlite3.Connection,
    crawl_id: str,
    query: str,
    interpreted: dict,
    strategy: dict,
    max_pages: int,
) -> None:
    conn.execute(
        """INSERT INTO crawl_jobs
           (crawl_id, query, interpreted, strategy, status, max_pages, started_at)
           VALUES (?, ?, ?, ?, 'pending', ?, ?)""",
        (
            crawl_id,
            query,
            json.dumps(interpreted, ensure_ascii=False),
            json.dumps(strategy, ensure_ascii=False),
            max_pages,
            int(time.time()),
        ),
    )
    conn.commit()


def latest_job(conn: sqlite3.Connection) -> dict | None:
    row = conn.execute(
        "SELECT * FROM crawl_jobs ORDER BY rowid DESC LIMIT 1"
    ).fetchone()
    return dict(row) if row else None


def resumable_job(conn: sqlite3.Connection) -> dict | None:
    """Crash sonrasi devam ettirilebilir son job (interrupted/paused/stopped)."""
    row = conn.execute(
        """SELECT * FROM crawl_jobs
           WHERE status IN ('interrupted', 'paused', 'stopped')
           ORDER BY rowid DESC LIMIT 1"""
    ).fetchone()
    return dict(row) if row else None


def set_job_status(conn: sqlite3.Connection, crawl_id: str, status: str) -> None:
    conn.execute(
        "UPDATE crawl_jobs SET status = ? WHERE crawl_id = ?", (status, crawl_id)
    )
    conn.commit()


# ---------------------------------------------------------------------------
# Frontier / events / stats
# ---------------------------------------------------------------------------


def frontier_counts(conn: sqlite3.Connection, crawl_id: str | None = None) -> dict:
    if crawl_id:
        rows = conn.execute(
            "SELECT status, COUNT(*) AS n FROM frontier WHERE crawl_id = ? GROUP BY status",
            (crawl_id,),
        ).fetchall()
        total = conn.execute(
            "SELECT COUNT(*) FROM frontier WHERE crawl_id = ?", (crawl_id,)
        ).fetchone()[0]
    else:
        rows = conn.execute(
            "SELECT status, COUNT(*) AS n FROM frontier GROUP BY status"
        ).fetchall()
        total = conn.execute("SELECT COUNT(*) FROM frontier").fetchone()[0]
    counts = {r["status"]: r["n"] for r in rows}
    counts["total"] = total
    counts.setdefault("pending", 0)
    return counts


def events_since(conn: sqlite3.Connection, since: int, limit: int = 500) -> list[dict]:
    rows = conn.execute(
        """SELECT id, ts, type, url, domain, data FROM events
           WHERE id > ? ORDER BY id ASC LIMIT ?""",
        (since, limit),
    ).fetchall()
    out = []
    for r in rows:
        item = {
            "id": r["id"],
            "ts": r["ts"],
            "type": r["type"],
        }
        if r["url"]:
            item["url"] = r["url"]
        if r["domain"]:
            item["domain"] = r["domain"]
        if r["data"]:
            try:
                item["data"] = json.loads(r["data"])
            except (json.JSONDecodeError, TypeError):
                item["data"] = {"raw": r["data"]}
        out.append(item)
    return out


def emit_event(conn: sqlite3.Connection, etype: str, url: str | None = None,
               domain: str | None = None, data: dict | None = None) -> None:
    from datetime import datetime, timezone

    conn.execute(
        "INSERT INTO events (ts, type, url, domain, data) VALUES (?, ?, ?, ?, ?)",
        (
            datetime.now(timezone.utc).isoformat(),
            etype,
            url,
            domain,
            json.dumps(data or {}, ensure_ascii=False),
        ),
    )
    conn.commit()


def get_stat(conn: sqlite3.Connection, key: str) -> dict | None:
    row = conn.execute("SELECT value FROM stats WHERE key = ?", (key,)).fetchone()
    if not row:
        return None
    try:
        return json.loads(row["value"])
    except (json.JSONDecodeError, TypeError):
        return None


def set_stat(conn: sqlite3.Connection, key: str, value: dict) -> None:
    conn.execute(
        "INSERT INTO stats (key, value) VALUES (?, ?) "
        "ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (key, json.dumps(value, ensure_ascii=False)),
    )
    conn.commit()


def push_seed_urls(conn: sqlite3.Connection, crawl_id: str, items: list[dict]) -> int:
    """Frontier'a tohum URL'leri ekler (dedupe + cross-crawl devralma).

    items: [{url, domain, priority, depth, source, geo_lat, geo_lon}]

    URL onceki bir crawl'a aitse satir bu crawl'a devredilir ve 'pending'
    yapilir (ayni sorguyla tekrar crawl baslatildiginda frontier bos kalmasin).
    Ayni crawl icinde url benzersizligi korunur; resume semasi degismez.
    """
    now = int(time.time())
    added = 0
    for it in items:
        cur = conn.execute(
            """INSERT OR IGNORE INTO frontier
               (url, domain, priority, depth, status, first_seen, crawl_id, source, geo_lat, geo_lon)
               VALUES (?, ?, ?, ?, 'pending', ?, ?, ?, ?, ?)""",
            (
                it["url"],
                it["domain"],
                it.get("priority", 50.0),
                it.get("depth", 0),
                now,
                crawl_id,
                it.get("source", "seed"),
                it.get("geo_lat"),
                it.get("geo_lon"),
            ),
        )
        if cur.rowcount and cur.rowcount > 0:
            added += cur.rowcount
            continue  # yeni satir
        # Satir var: baska crawl'a aitse devral
        cur = conn.execute(
            """UPDATE frontier
               SET crawl_id = ?, status = 'pending',
                   priority = MAX(priority, ?), depth = MIN(depth, ?),
                   geo_lat = COALESCE(?, geo_lat), geo_lon = COALESCE(?, geo_lon)
               WHERE url = ? AND crawl_id != ?""",
            (
                crawl_id,
                it.get("priority", 50.0),
                it.get("depth", 0),
                it.get("geo_lat"),
                it.get("geo_lon"),
                it["url"],
                crawl_id,
            ),
        )
        if cur.rowcount and cur.rowcount > 0:
            added += cur.rowcount
    conn.commit()
    return added
