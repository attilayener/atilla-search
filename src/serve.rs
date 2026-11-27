//! Rust daemon: axum HTTP sunucusu (/health, /search) + crawl supervisor.
//! Kontrol (RUN/PAUSE/STOP) SQLite control tablosu uzerinden calisir;
//! boylece FastAPI, CLI ve baska process'ler ayni daemon'u yonetebilir.
//! SSE ve admin endpoint'leri FastAPI tarafindadir; burada yalnizca
//! index sahibi olan islemin sundugu search bulunur.

use crate::config::Config;
use crate::control::{self, DESIRED_RUN, DESIRED_STOP};
use crate::crawler::{self, CrawlEngine};
use crate::db::Db;
use crate::events::{self, event_type};
use crate::indexer::Indexer;
use crate::models::{SearchRequest, SearchResponse};
use anyhow::{Context, Result};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::OptionalExtension;
use std::sync::Arc;
use url::Url;

pub struct AppState {
    pub db: Db,
    pub cfg: Config,
    pub indexer: Arc<Indexer>,
}

/// Crawler icin Fetcher olustur.
pub fn build_fetcher(cfg: &Config) -> Arc<crate::fetch::Fetcher> {
    Arc::new(crate::fetch::Fetcher::new(crate::fetch::FetchOptions {
        max_bytes: cfg.crawler.max_html_response_mb * 1024 * 1024,
        max_redirects: cfg.crawler.max_redirects,
        timeout: std::time::Duration::from_secs(cfg.crawler.request_timeout_seconds),
        user_agent: cfg.crawler.user_agent.clone(),
        allow_private_hosts: cfg.crawler.allow_private_hosts,
    }))
}

pub async fn run(cfg: Config, db: Db, indexer: Arc<Indexer>) -> Result<()> {
    let state = AppState {
        db: db.clone(),
        cfg: cfg.clone(),
        indexer: indexer.clone(),
    };
    let app = Router::new()
        .route("/health", get(health))
        .route("/search", post(search).get(search_get))
        .with_state(Arc::new(state));

    let addr = format!("{}:{}", cfg.server_host, cfg.server_port);
    let listener = tokio::net::TcpListener::bind(&addr).await.with_context(|| {
        format!(
            "{} adresi dinlenemedi (port {} baska bir surec tarafindan kullaniliyor olabilir)",
            addr, cfg.server_port
        )
    })?;

    // YENI OTURUM: kontrol durumunu sifirla. Control tablosu kalicidir; onceki
    // oturumdan kalan STOP/PAUSE degeri yeni sureci aninda oldurmemeli.
    // (Crawl job'lari kendi basina crash recovery ile yonetilir.)
    control::set_desired(&db, control::DESIRED_IDLE);
    control::set_actual(&db, control::ACTUAL_IDLE);

    crate::logging::info(&format!("Atilla daemon dinliyor: http://{}", addr));

    // Supervisor: control tablosunu izler, crawl motorlarini yonetir.
    // NOT: Supervisor'in omru process omruyle sinirlidir; desired=STOP
    // yalnizca CRAWLER'i durdurur, daemon'u degil.
    let sup_cfg = cfg.clone();
    let sup_db = db.clone();
    let sup_indexer = indexer.clone();
    let supervisor = tokio::spawn(supervise(sup_cfg, sup_db, sup_indexer));

    // Ctrl+C -> graceful shutdown:
    //   1) crawler'a kalici STOP isareti (aktif istekler biter, index commit
    //      edilir, frontier kaydedilir)
    //   2) crawler'in guvenli durmasini bekle (shutdown_timeout siniri ile)
    //   3) axum sunucusunu kapat
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let ctrl_db = db.clone();
    let shutdown_timeout = std::time::Duration::from_secs(cfg.shutdown_timeout_seconds);
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            crate::logging::info("CTRL+C: graceful shutdown baslatildi");
            control::set_desired(&ctrl_db, DESIRED_STOP);
            events::emit_simple(
                &ctrl_db,
                event_type::SHUTDOWN,
                "CTRL+C alindi: aktif istekler tamamlaniyor, index ve frontier kaydediliyor",
            );
            // Crawler'in guvenli durmasini bekle
            let deadline = std::time::Instant::now() + shutdown_timeout;
            while std::time::Instant::now() < deadline {
                let actual = control::get(&ctrl_db).actual;
                if matches!(
                    actual.as_str(),
                    control::ACTUAL_STOPPED
                        | control::ACTUAL_COMPLETED
                        | control::ACTUAL_IDLE
                        | control::ACTUAL_ERROR
                ) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            let _ = shutdown_tx.send(true);
        }
    });

    // HTTP sunucusu YALNIZCA yukaridaki Ctrl+C akisi ile kapanir.
    // Crawl STOP/PAUSE/IDLE durumlarinda daemon ayakta kalir.
    let mut shutdown_rx = shutdown_rx;
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = shutdown_rx.wait_for(|v| *v).await;
        })
        .await?;
    let _ = supervisor.abort();
    crate::logging::info("Daemon kapandi");
    Ok(())
}

// ---------------------------------------------------------------------------
// Supervisor: istenen crawl job'unu baslatir; motor pause/stop'u kendi okur.
// ---------------------------------------------------------------------------

async fn supervise(cfg: Config, db: Db, indexer: Arc<Indexer>) {
    // Crash recovery: yarim kalan job'lari isaretle
    {
        let conn = db.conn();
        let n = conn
            .execute(
                "UPDATE crawl_jobs SET status = 'interrupted' WHERE status IN ('running','paused')",
                [],
            )
            .unwrap_or(0);
        if n > 0 {
            crate::logging::warn(&format!(
                "Crash recovery: {} yarim kalmis crawl 'interrupted' olarak isaretlendi",
                n
            ));
            events::emit_simple(
                &db,
                event_type::DISCOVERY,
                "Onceki yarim kalmis crawl bulundu (INTERRUPTED) - resume edilebilir",
            );
        }
    }
    control::set_actual(&db, control::ACTUAL_IDLE);

    let fetcher = build_fetcher(&cfg);
    let mut engine: Option<tokio::task::JoinHandle<()>> = None;

    loop {
        // Biten motorlari temizle
        let mut reaped = false;
        if let Some(h) = &engine {
            if h.is_finished() {
                let h = engine.take().unwrap();
                let _ = h.await;
                reaped = true;
                control::set_actual(&db, control::ACTUAL_IDLE);
                control::set_desired(&db, control::DESIRED_IDLE);
            }
        }
        let _ = reaped;
        let cs = control::get(&db);
        if cs.desired == DESIRED_RUN && engine.is_none() {
            match pick_job(&db) {
                Some((crawl_id, strategy_json, max_pages)) => {
                    {
                        // job'u calisiyor olarak isaretle
                        let conn = db.conn();
                        let _ = conn.execute(
                            "UPDATE crawl_jobs SET status = 'running' WHERE crawl_id = ?1",
                            rusqlite::params![crawl_id],
                        );
                    }
                    let strategy = serde_json::from_str(&strategy_json).unwrap_or_default();
                    let ctx = crawler::build_ctx(
                        db.clone(),
                        cfg.clone(),
                        indexer.clone(),
                        fetcher.clone(),
                        crawl_id.clone(),
                        strategy,
                        max_pages.max(1) as u64,
                    );
                    control::set_actual(&db, control::ACTUAL_STARTING);
                    crate::logging::info(&format!("Crawl baslatiliyor: {}", crawl_id));
                    let h = tokio::spawn(async move {
                        if let Err(e) = CrawlEngine::run(ctx).await {
                            crate::logging::error(&format!("crawl motoru hatasi: {e}"));
                        }
                    });
                    engine = Some(h);
                }
                None => {
                    // calistirilacak job yok
                    control::set_desired(&db, control::DESIRED_IDLE);
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
}

fn pick_job(db: &Db) -> Option<(String, String, i64)> {
    let conn = db.conn();
    // once yeni (pending), sonra devam edilebilir (interrupted) job'lar
    conn.query_row(
        "SELECT crawl_id, COALESCE(strategy,'{}'), max_pages FROM crawl_jobs
         WHERE status = 'pending' ORDER BY rowid DESC LIMIT 1",
        [],
        row_job,
    )
    .optional()
    .unwrap_or(None)
    .or_else(|| {
        conn.query_row(
            "SELECT crawl_id, COALESCE(strategy,'{}'), max_pages FROM crawl_jobs
             WHERE status = 'interrupted' ORDER BY rowid DESC LIMIT 1",
            [],
            row_job,
        )
        .optional()
        .unwrap_or(None)
    })
}

fn row_job(row: &rusqlite::Row) -> rusqlite::Result<(String, String, i64)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
}

// ---------------------------------------------------------------------------
// HTTP handler'lar
// ---------------------------------------------------------------------------

async fn health() -> impl IntoResponse {
    Json(serde_json::json!({ "status": "ok", "service": "atilla-daemon" }))
}

async fn search(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SearchRequest>,
) -> Result<Json<SearchResponse>, (StatusCode, String)> {
    state
        .indexer
        .search(&req)
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

/// GET /search?q=samsun+d%C3%B6ner&city=Samsun&page=1
/// (curl ve tarayici ile hizli test icin; FastAPI yine POST kullanir)
async fn search_get(
    State(state): State<Arc<AppState>>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<SearchResponse>, (StatusCode, String)> {
    let q = params.get("q").cloned().unwrap_or_default();
    let terms: Vec<String> = crate::textnorm::tokenize(&q)
        .into_iter()
        .filter(|t| !crate::textnorm::is_stopword(t))
        .collect();
    let req = SearchRequest {
        terms,
        phrases: vec![],
        city: params.get("city").cloned(),
        region: params.get("region").cloned(),
        country: params.get("country").cloned(),
        site_types: params
            .get("site_type")
            .map(|s| s.split(',').map(|x| x.trim().to_string()).collect())
            .unwrap_or_default(),
        language: params.get("language").cloned(),
        domain: params.get("domain").cloned(),
        tld: params.get("tld").cloned(),
        location_strict: params
            .get("strict")
            .map(|s| s == "1" || s == "true")
            .unwrap_or(false),
        page: params
            .get("page")
            .and_then(|p| p.parse().ok())
            .unwrap_or(1),
        page_size: params
            .get("page_size")
            .and_then(|p| p.parse().ok())
            .unwrap_or(10),
        max_per_domain: state.cfg.max_results_per_domain,
    };
    state
        .indexer
        .search(&req)
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

/// CLI `search` komutu icin: indeksten arama yapar.
pub fn cli_search(cfg: &Config, query: &str, page: usize) -> Result<()> {
    let indexer = Indexer::open(&cfg.index_dir(), false, 0)?;
    if indexer.num_docs() == 0 {
        println!("Index bosc.");
        return Ok(());
    }
    let terms: Vec<String> = crate::textnorm::tokenize(query)
        .into_iter()
        .filter(|t| !crate::textnorm::is_stopword(t))
        .collect();
    let req = SearchRequest {
        terms,
        phrases: vec![],
        city: None,
        region: None,
        country: None,
        site_types: vec![],
        language: None,
        domain: None,
        tld: None,
        location_strict: false,
        page,
        page_size: 10,
        max_per_domain: cfg.max_results_per_domain,
    };
    let resp = indexer.search(&req)?;
    println!("Toplam: {} ({} ms)\n", resp.total, resp.took_ms);
    for (i, r) in resp.results.iter().enumerate() {
        println!(
            "{}.\x20{}\n   {}\n   {}\n   puan: {} | tur: {}\n",
            i + 1 + (resp.page - 1) * resp.page_size,
            r.title,
            r.url,
            r.snippet,
            r.score,
            r.site_type.as_deref().unwrap_or("-")
        );
    }
    Ok(())
}

/// Basit URL dogrulama yardimcisi (CLI discover icin).
pub fn parse_origin(s: &str) -> Result<Url> {
    let u = Url::parse(s)?;
    let port = match u.port() {
        Some(p) => format!(":{p}"),
        None => String::new(),
    };
    Url::parse(&format!(
        "{}://{}{}",
        u.scheme(),
        u.host_str().unwrap_or_default(),
        port
    ))
    .map_err(|e| anyhow::anyhow!("{e}"))
}
