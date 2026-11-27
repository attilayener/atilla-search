"""Atilla Arama - FastAPI katmani.

Endpointler (spec 42):
  GET  /search?q=&page=
  GET  /stats
  GET  /health
  GET  /admin/frontier
  GET  /admin/index
  GET  /admin/disk
  GET  /admin/domains
  GET  /admin/history
  GET  /admin/rejected
  GET  /api/events/stream        (SSE)
  GET  /api/crawl/status
  POST /api/crawl/start
  POST /api/crawl/pause
  POST /api/crawl/resume
  POST /api/crawl/stop
  POST /api/query/interpret      (akilli acilis ekrani icin)
"""

from __future__ import annotations

import asyncio
import time
from contextlib import asynccontextmanager
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

import uvicorn
from fastapi import FastAPI, Query, Request
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import JSONResponse, StreamingResponse
from pydantic import BaseModel

from . import db as dbm
from . import discovery, sysstats
from .query_engine import RuleBasedQueryEngine
from .search_client import DaemonNotRunning, SearchClient, build_search_request

CONFIG = dbm.load_config()
DATA_DIR = Path(CONFIG["data_dir"])
DB_PATH = dbm.db_path_from_config(CONFIG)
# Rust daemon daha once calismamis olabilir: semayi garanti et
DATA_DIR.mkdir(parents=True, exist_ok=True)
_ensure_conn = dbm.connect(DB_PATH)
dbm.ensure_schema(_ensure_conn)
_ensure_conn.close()
QUERY_ENGINE = RuleBasedQueryEngine()
SEARCH = SearchClient(
    base_url=f"http://{CONFIG.get('server_host', '127.0.0.1')}:{CONFIG.get('server_port', 8900)}"
)

# Kaldigi yerden devam edilebilir crawl var mi (crash recovery)
RESUMABLE_INFO: dict | None = None


@asynccontextmanager
async def lifespan(app: FastAPI):
    DATA_DIR.mkdir(parents=True, exist_ok=True)
    conn = dbm.connect(DB_PATH)
    dbm.ensure_schema(conn)  # Rust daha once calismamis olabilir
    global RESUMABLE_INFO
    job = dbm.resumable_job(conn)
    if job and job["status"] == "interrupted":
        RESUMABLE_INFO = {
            "crawl_id": job["crawl_id"],
            "query": job["query"],
            "status": "interrupted",
            "pages_crawled": job["pages_crawled"],
            "pages_indexed": job["pages_indexed"],
            "message": "Onceki crawl bulundu (yarim kalmis).",
        }
    conn.close()
    yield


app = FastAPI(
    title="Atilla Arama",
    description="Mini web arama motoru - query understanding + search + admin",
    version="0.1.0",
    lifespan=lifespan,
)

app.add_middleware(
    CORSMiddleware,
    allow_origins=["http://localhost:3000", "http://127.0.0.1:3000"],
    allow_credentials=False,
    allow_methods=["*"],
    allow_headers=["*"],
)


# ---------------------------------------------------------------------------
# Modeller
# ---------------------------------------------------------------------------


class InterpretRequest(BaseModel):
    q: str
    advanced: dict[str, Any] | None = None


class StartRequest(BaseModel):
    q: str
    advanced: dict[str, Any] | None = None


class ControlResponse(BaseModel):
    ok: bool
    message: str


# ---------------------------------------------------------------------------
# Arama
# ---------------------------------------------------------------------------


@app.get("/search")
async def search(
    q: str = Query(..., min_length=1),
    page: int = Query(1, ge=1),
    page_size: int = Query(10, ge=1, le=50),
    strict_location: bool = False,
):
    """Dogal dil sorgusu -> yorumla -> Rust daemon uzerinde BM25 arama."""
    interp = QUERY_ENGINE.interpret(q)
    interpretation = interp["interpreted"]
    request = build_search_request(
        interpretation, q, page=page, page_size=page_size,
        strict_location=strict_location,
    )
    try:
        results = await SEARCH.search(request)
    except DaemonNotRunning as e:
        return JSONResponse(
            status_code=503,
            content={
                "query": q,
                "interpreted_query": interpretation,
                "total": 0,
                "results": [],
                "error": str(e),
            },
        )
    return {
        "query": q,
        "interpreted_query": interpretation,
        "total": results.get("total", 0),
        "page": results.get("page", page),
        "page_size": results.get("page_size", page_size),
        "took_ms": results.get("took_ms", 0),
        "results": results.get("results", []),
    }


@app.post("/api/query/interpret")
async def interpret_query(req: InterpretRequest):
    """Akilli acilis ekrani: sorguyu yorumla, BAŞLAT oncesi ozeti goster."""
    result = QUERY_ENGINE.interpret(req.q, req.advanced)
    return {
        "query": req.q,
        "interpreted_query": result["interpreted"],
        "strategy": result["strategy"],
    }


# ---------------------------------------------------------------------------
# Crawl kontrolü
# ---------------------------------------------------------------------------


@app.post("/api/crawl/start")
async def crawl_start(req: StartRequest):
    """Yeni crawl olustur: yorumla -> job yarat -> discovery -> RUN."""
    result = QUERY_ENGINE.interpret(req.q, req.advanced)
    interpretation = result["interpreted"]
    strategy = result["strategy"]

    max_pages = (req.advanced or {}).get("max_pages", strategy.get("max_pages", 1000))
    crawl_id = f"crawl_{datetime.now(timezone.utc).strftime('%Y%m%d_%H%M%S')}"

    conn = dbm.connect(DB_PATH)
    try:
        dbm.create_crawl_job(conn, crawl_id, req.q, interpretation, strategy, max_pages)
        dbm.emit_event(
            conn,
            "CRAWL_START",
            data={
                "crawl_id": crawl_id,
                "query": req.q,
                "scope": interpretation["scope"],
                "message": f"Crawl job olusturuldu: {req.q}",
            },
        )
        # Discovery arka planda: Rust daemon RUN gorunce crawl'a baslar;
        # frontier'a eklenen tohumlar aninda islenir.
        asyncio.create_task(
            _discovery_task(crawl_id, interpretation, strategy)
        )
        # Daemon'u uyandir
        dbm.set_control_desired(conn, "RUN")
    finally:
        conn.close()

    return {
        "ok": True,
        "crawl_id": crawl_id,
        "interpreted_query": interpretation,
        "strategy": strategy,
        "message": "Crawl baslatildi",
    }


async def _discovery_task(crawl_id: str, interpretation: dict, strategy: dict):
    conn = dbm.connect(DB_PATH)
    try:
        await discovery.run_discovery(CONFIG, conn, crawl_id, interpretation, strategy)
    finally:
        conn.close()


@app.post("/api/crawl/pause", response_model=ControlResponse)
async def crawl_pause():
    conn = dbm.connect(DB_PATH)
    try:
        dbm.set_control_desired(conn, "PAUSE")
        dbm.emit_event(conn, "PAUSE", data={"message": "Kullanici PAUSE istedi"})
        job = dbm.latest_job(conn)
        if job and job["status"] == "running":
            dbm.set_job_status(conn, job["crawl_id"], "paused")
    finally:
        conn.close()
    return ControlResponse(
        ok=True,
        message="PAUSE istendi: yeni URL alinmayacak, aktif istekler tamamlanacak, "
        "index ve frontier kaydedilecek.",
    )


@app.post("/api/crawl/resume", response_model=ControlResponse)
async def crawl_resume():
    global RESUMABLE_INFO
    conn = dbm.connect(DB_PATH)
    try:
        # Duraklatilmis/durdurulmus/interrupted job'u devam ettir
        job = dbm.resumable_job(conn) or dbm.latest_job(conn)
        if not job:
            return ControlResponse(ok=False, message="Devam ettirilecek crawl yok")
        if job["status"] in ("paused", "stopped", "interrupted"):
            dbm.set_job_status(conn, job["crawl_id"], "pending")
        dbm.set_control_desired(conn, "RUN")
        dbm.emit_event(
            conn, "RESUME", data={"crawl_id": job["crawl_id"], "message": "Crawl devam ettiriliyor"}
        )
        RESUMABLE_INFO = None
        return ControlResponse(ok=True, message=f"Crawl devam ettiriliyor: {job['crawl_id']}")
    finally:
        conn.close()


@app.post("/api/crawl/stop", response_model=ControlResponse)
async def crawl_stop():
    conn = dbm.connect(DB_PATH)
    try:
        dbm.set_control_desired(conn, "STOP")
        dbm.emit_event(conn, "STOP", data={"message": "Kullanici STOP istedi"})
        job = dbm.latest_job(conn)
        if job and job["status"] in ("running", "paused", "pending"):
            dbm.set_job_status(conn, job["crawl_id"], "stopped")
    finally:
        conn.close()
    return ControlResponse(
        ok=True,
        message="STOP istendi: aktif istekler kontrollu sonlandirilacak, index "
        "commit edilecek, frontier kaydedilecek.",
    )


@app.get("/api/crawl/status")
async def crawl_status():
    """Dashboard ana durum: kontrol + job + canli istatistik + frontier."""
    conn = dbm.connect(DB_PATH)
    try:
        control = dbm.get_control(conn)
        job = dbm.latest_job(conn)
        live = dbm.get_stat(conn, "live_stats")
        counts = dbm.frontier_counts(conn, job["crawl_id"] if job else None)
        events_cap = dbm.events_since(conn, 0, 1)
    finally:
        conn.close()
    return {
        "control": control,
        "job": job,
        "live_stats": live,
        "frontier": counts,
        "resumable": RESUMABLE_INFO,
        "daemon_alive": await SEARCH.health(),
    }


# ---------------------------------------------------------------------------
# SSE: canli olay akisi
# ---------------------------------------------------------------------------


@app.get("/api/events/stream")
async def events_stream(request: Request, since: int = 0):
    """Server-Sent Events: crawler olaylarini canli stream eder."""

    async def generator():
        last_id = since
        heartbeat = 0.0
        conn = dbm.connect(DB_PATH)
        try:
            while True:
                if await request.is_disconnected():
                    break
                events = dbm.events_since(conn, last_id, 200)
                for ev in events:
                    last_id = ev["id"]
                    yield f"id: {ev['id']}\ndata: {__import__('json').dumps(ev, ensure_ascii=False)}\n\n"
                if not events:
                    heartbeat += 0.4
                    if heartbeat >= 15:
                        heartbeat = 0.0
                        yield ": heartbeat\n\n"
                    await asyncio.sleep(0.4)
        finally:
            conn.close()

    return StreamingResponse(
        generator(),
        media_type="text/event-stream",
        headers={
            "Cache-Control": "no-cache",
            "Connection": "keep-alive",
            "X-Accel-Buffering": "no",
        },
    )


@app.get("/api/events")
async def events_list(since: int = 0, limit: int = 200):
    conn = dbm.connect(DB_PATH)
    try:
        return {"events": dbm.events_since(conn, since, limit)}
    finally:
        conn.close()


# ---------------------------------------------------------------------------
# Admin / istatistik
# ---------------------------------------------------------------------------


@app.get("/health")
async def health():
    return {
        "status": "ok",
        "service": "atilla-api",
        "daemon_alive": await SEARCH.health(),
        "time": datetime.now(timezone.utc).isoformat(),
    }


@app.get("/stats")
async def stats():
    conn = dbm.connect(DB_PATH)
    try:
        control = dbm.get_control(conn)
        job = dbm.latest_job(conn)
        live = dbm.get_stat(conn, "live_stats")
        counts = dbm.frontier_counts(conn, job["crawl_id"] if job else None)
        docs = conn.execute("SELECT COUNT(*) FROM docs").fetchone()[0]
        domains = conn.execute("SELECT COUNT(*) FROM domains").fetchone()[0]
    finally:
        conn.close()
    return {
        "control": control,
        "job": job,
        "live_stats": live,
        "frontier": counts,
        "docs": docs,
        "domains": domains,
        "system": sysstats.system_stats(),
        "api_process": sysstats.api_process_stats(),
        "disk": sysstats.disk_usage(DATA_DIR),
    }


@app.get("/admin/frontier")
async def admin_frontier(limit: int = 20):
    conn = dbm.connect(DB_PATH)
    try:
        job = dbm.latest_job(conn)
        counts = dbm.frontier_counts(conn, job["crawl_id"] if job else None)
        top = conn.execute(
            """SELECT url, domain, priority, depth FROM frontier
               WHERE status = 'pending' ORDER BY priority DESC, id ASC LIMIT ?""",
            (limit,),
        ).fetchall()
        recent = conn.execute(
            """SELECT url, domain, source, referrer,
                      datetime(first_seen, 'unixepoch') AS ts
               FROM frontier ORDER BY id DESC LIMIT ?""",
            (limit,),
        ).fetchall()
    finally:
        conn.close()
    return {
        "counts": counts,
        "top_priority": [dict(r) for r in top],
        "recent_discovered": [dict(r) for r in recent],
    }


@app.get("/admin/discovery-chain")
async def admin_discovery_chain(url: str, max_hops: int = 10):
    """Bir URL'in kesif zincirini geriye dogru yurur.

    Her frontier satiri, URL'in hangi sayfadan bulundugunu (referrer)
    tutar. Tohuma ulasana kadar geriye dogru takip eder ve zinciri
    (tohum -> ... -> URL) listeler. Siteden siteye sicramanin
    gorsellestirilmesi icin kullanilir.
    """
    conn = dbm.connect(DB_PATH)
    try:
        chain = []
        current = url.strip()
        seen = {current}
        for _ in range(max_hops):
            row = conn.execute(
                """SELECT url, domain, source, depth, priority, referrer,
                          status, datetime(first_seen, 'unixepoch') AS ts
                   FROM frontier WHERE url = ?""",
                (current,),
            ).fetchone()
            if row is None:
                chain.insert(
                    0, {"url": current, "note": "frontier'da bulunamadi"}
                )
                break
            chain.insert(0, dict(row))
            ref = row["referrer"]
            if not ref or ref in seen:
                break
            seen.add(ref)
            current = ref
    finally:
        conn.close()
    return {"url": url, "chain": chain, "hops": max(0, len(chain) - 1)}


@app.get("/admin/index")
async def admin_index():
    conn = dbm.connect(DB_PATH)
    try:
        docs = conn.execute("SELECT COUNT(*) FROM docs").fetchone()[0]
        recent = conn.execute(
            """SELECT title, domain, url, relevance_score, site_type,
                      datetime(crawl_date, 'unixepoch') AS crawl_date
               FROM docs ORDER BY id DESC LIMIT 20"""
        ).fetchall()
        by_type = conn.execute(
            "SELECT site_type, COUNT(*) AS n FROM docs GROUP BY site_type ORDER BY n DESC"
        ).fetchall()
    finally:
        conn.close()
    disk = sysstats.disk_usage(DATA_DIR)
    return {
        "docs": docs,
        "recent_indexed": [dict(r) for r in recent],
        "by_site_type": [dict(r) for r in by_type],
        "index_size": disk["tantivy"],
        "index_size_bytes": disk["tantivy_bytes"],
    }


@app.get("/admin/disk")
async def admin_disk():
    return {
        "data_dir": str(DATA_DIR.resolve()),
        "disk": sysstats.disk_usage(DATA_DIR),
        "system": sysstats.system_stats(),
        "api_process": sysstats.api_process_stats(),
    }


@app.get("/admin/domains")
async def admin_domains(limit: int = 30):
    conn = dbm.connect(DB_PATH)
    try:
        rows = conn.execute(
            """SELECT domain,
                      SUM(CASE WHEN status IN ('done','duplicate') THEN 1 ELSE 0 END) AS crawled,
                      SUM(CASE WHEN status = 'rejected' THEN 1 ELSE 0 END) AS rejected,
                      SUM(CASE WHEN status = 'pending' THEN 1 ELSE 0 END) AS queued,
                      COUNT(*) AS total,
                      MAX(last_crawled) AS last_crawl
               FROM frontier GROUP BY domain
               ORDER BY crawled DESC, total DESC LIMIT ?""",
            (limit,),
        ).fetchall()
        pages = conn.execute(
            "SELECT domain, pages FROM domains ORDER BY pages DESC LIMIT ?",
            (limit,),
        ).fetchall()
    finally:
        conn.close()
    return {
        "domains": [dict(r) for r in rows],
        "indexed_pages": [dict(r) for r in pages],
    }


@app.get("/admin/rejected")
async def admin_rejected(limit: int = 30):
    conn = dbm.connect(DB_PATH)
    try:
        rows = conn.execute(
            """SELECT url, COALESCE(content_type, '') AS content_type,
                      COALESCE(error, '') AS reason
               FROM frontier WHERE status = 'rejected'
               ORDER BY id DESC LIMIT ?""",
            (limit,),
        ).fetchall()
        robots = conn.execute(
            "SELECT url FROM frontier WHERE status = 'robots_blocked' ORDER BY id DESC LIMIT ?",
            (limit,),
        ).fetchall()
        oversized = conn.execute(
            "SELECT url, COALESCE(error,'') AS reason FROM frontier WHERE status = 'rejected' AND error LIKE '%buyuk%' LIMIT ?",
            (limit,),
        ).fetchall()
    finally:
        conn.close()
    return {
        "rejected": [dict(r) for r in rows],
        "robots_blocked": [dict(r) for r in robots],
        "oversized": [dict(r) for r in oversized],
    }


@app.get("/admin/history")
async def admin_history(limit: int = 50):
    conn = dbm.connect(DB_PATH)
    try:
        rows = conn.execute(
            """SELECT crawl_id, query, status, max_pages, pages_crawled,
                      pages_indexed, discovered_urls,
                      datetime(started_at, 'unixepoch') AS started,
                      datetime(ended_at, 'unixepoch') AS ended
               FROM crawl_jobs ORDER BY rowid DESC LIMIT ?""",
            (limit,),
        ).fetchall()
    finally:
        conn.close()
    disk = sysstats.disk_usage(DATA_DIR)
    out = []
    for r in rows:
        d = dict(r)
        d["disk_size"] = disk["total"]
        out.append(d)
    return {"history": out}


def run() -> None:
    """uvicorn ile baslat (python -m api.main)."""
    uvicorn.run(
        "api.main:app",
        host="127.0.0.1",
        port=8000,
        reload=False,
        log_level="info",
    )


if __name__ == "__main__":
    run()
