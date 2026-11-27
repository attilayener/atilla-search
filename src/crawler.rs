//! Crawler motoru: global concurrency 32, per-domain concurrency 2,
//! request delay, robots.txt, retry/backoff, content dedupe, relevance,
//! Tantivy indexleme, pause/stop/resume ve graceful shutdown.
//!
//! HAM HTML ASLA DISKE YAZILMAZ: body Vec<u8> olarak RAM'de tasinir,
//! islenir ve kapsam sonunda atilir.

use crate::classifier;
use crate::config::Config;
use crate::db::{unix_now, Db};
use crate::events::{self, event_type};
use crate::fetch::{self, FetchOptions, Fetcher};
use crate::frontier;
use crate::indexer::{DocMeta, Indexer};
use crate::models::{FrontierItem, PushItem, Strategy};
use crate::parser;
use crate::relevance;
use crate::robots::{self, Robots};
use crate::textnorm::{detect_language, fold};
use crate::urlnorm;
use anyhow::Result;
use dashmap::DashMap;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use url::Url;

// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct EngineStats {
    pub pages_crawled: AtomicU64,
    pub pages_indexed: AtomicU64,
    pub failed: AtomicU64,
    pub rejected: AtomicU64,
    pub duplicates: AtomicU64,
    pub robots_blocked: AtomicU64,
    pub low_relevance: AtomicU64,
    pub discovered: AtomicU64,
    pub requests: AtomicU64,
    pub bytes_downloaded: AtomicU64,
    pub in_flight: AtomicUsize,
    latencies: Mutex<VecDeque<u32>>,
    started: Mutex<Option<Instant>>,
}

#[derive(Serialize, Clone, Default)]
pub struct CurrentPanel {
    pub url: String,
    pub domain: String,
    pub http_status: Option<u16>,
    pub content_type: Option<String>,
    pub response_bytes: Option<u64>,
    pub depth: Option<usize>,
    pub priority: Option<f64>,
    pub relevance_score: Option<f64>,
}

struct DomainGate {
    sem: Arc<Semaphore>,
    last_request: tokio::sync::Mutex<Instant>,
}

pub struct Ctx {
    pub db: Db,
    pub cfg: Config,
    pub indexer: Arc<Indexer>,
    pub fetcher: Arc<Fetcher>,
    pub crawl_id: String,
    pub strategy: Strategy,
    pub max_pages: u64,
    pub max_depth: usize,
    pub stats: Arc<EngineStats>,
    pub current: Mutex<CurrentPanel>,
    gates: DashMap<String, Arc<DomainGate>>,
    robots_cache: DashMap<String, Option<Arc<Robots>>>,
    pub force_stop: Arc<AtomicBool>,
    pub paused: Arc<AtomicBool>,
    /// Domain basina indekslenen sayfa sayaci (max_pages_per_domain icin).
    pub domain_crawled: DashMap<String, u64>,
    since_commit: AtomicUsize,
    last_commit: Mutex<Instant>,
}

impl Ctx {
    fn gate(&self, domain: &str) -> Arc<DomainGate> {
        self.gates
            .entry(domain.to_string())
            .or_insert_with(|| {
                Arc::new(DomainGate {
                    sem: Arc::new(Semaphore::new(self.cfg.crawler.per_domain_concurrency)),
                    last_request: tokio::sync::Mutex::new(Instant::now() - Duration::from_secs(3600)),
                })
            })
            .clone()
    }

    async fn robots_for(&self, origin: &Url, domain: &str) -> Option<Arc<Robots>> {
        if !self.cfg.crawler.respect_robots {
            return None;
        }
        if let Some(r) = self.robots_cache.get(domain) {
            return r.clone();
        }
        let fetched = crate::discovery::fetch_robots_txt(&self.fetcher, origin).await;
        let robots = fetched.map(|txt| Arc::new(robots::parse(&txt, robots::USER_AGENT_TOKEN)));
        self.robots_cache.insert(domain.to_string(), robots.clone());
        robots
    }

    /// Politeness: domain basina minimum istek araligi (robots crawl-delay ile).
    async fn respect_delay(&self, gate: &DomainGate, extra_delay_ms: Option<u64>) {
        let base = self.cfg.crawler.request_delay_ms;
        let delay_ms = extra_delay_ms.unwrap_or(0).max(base);
        let mut last = gate.last_request.lock().await;
        let since = last.elapsed();
        let need = Duration::from_millis(delay_ms);
        if since < need {
            tokio::time::sleep(need - since).await;
        }
        *last = Instant::now();
    }
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

pub struct CrawlEngine;

impl CrawlEngine {
    /// Yeni bir crawl calistir. `crawl_id` crawl_jobs tablosunda olmali.
    pub async fn run(ctx: Arc<Ctx>) -> Result<()> {
        *ctx.stats.started.lock().unwrap() = Some(Instant::now());
        ctx.stats
            .pages_crawled
            .store(job_pages_crawled(&ctx.db, &ctx.crawl_id), Ordering::Relaxed);
        events::emit(
            &ctx.db,
            event_type::CRAWL_START,
            None,
            None,
            serde_json::json!({ "crawl_id": ctx.crawl_id, "max_pages": ctx.max_pages }),
        );
        crate::control::set_actual(&ctx.db, crate::control::ACTUAL_CRAWLING);

        let global = Arc::new(Semaphore::new(ctx.cfg.crawler.global_concurrency));
        let mut idle_secs = 0u64;
        // Commit throttle: interval KULLANMA (tick() döngüyü periyot kadar
        // bloklar -> pop basina 2 sn gecikme). Bunun yerine gecisme bak.
        let mut last_commit_check = Instant::now();
        let commit_check_interval =
            Duration::from_secs(ctx.cfg.index.commit_interval_secs.max(1).min(5));

        // stats flush + event cap gorevleri
        let flush_ctx = ctx.clone();
        let flush_db = ctx.db.clone();
        let flush_handle = tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            loop {
                tick.tick().await;
                flush_stats(&flush_ctx, &flush_db);
                if flush_ctx.force_stop.load(Ordering::Relaxed) {
                    break;
                }
            }
        });

        let result = async {
            loop {
                // --- Kontrol durumlarini yokla (SQLite uzerinden, cross-process) ---
                let cs = crate::control::get(&ctx.db);
                let stopping = ctx.force_stop.load(Ordering::Relaxed)
                    || cs.desired == crate::control::DESIRED_STOP;
                if stopping {
                    break;
                }
                if cs.desired == crate::control::DESIRED_PAUSE || ctx.paused.load(Ordering::Relaxed)
                {
                    // PAUSE: yeni URL baslatma, aktif isteklerin guvenli
                    // tamamlanmasini bekle, commit et, durumu kaydet.
                    crate::control::set_actual(&ctx.db, crate::control::ACTUAL_STOPPING);
                    wait_in_flight(&ctx).await;
                    ctx.indexer.commit()?;
                    set_job_status(&ctx.db, &ctx.crawl_id, "paused");
                    crate::control::set_actual(&ctx.db, crate::control::ACTUAL_PAUSED);
                    events::emit_simple(
                        &ctx.db,
                        event_type::PAUSE,
                        "Crawl duraklatildi: frontier kaydedildi, index commit edildi",
                    );
                    // Resume bekle
                    loop {
                        let cs = crate::control::get(&ctx.db);
                        if ctx.force_stop.load(Ordering::Relaxed)
                            || cs.desired == crate::control::DESIRED_STOP
                        {
                            break;
                        }
                        if cs.desired == crate::control::DESIRED_RUN
                            && !ctx.paused.load(Ordering::Relaxed)
                        {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    }
                    let cs = crate::control::get(&ctx.db);
                    if cs.desired == crate::control::DESIRED_STOP
                        || ctx.force_stop.load(Ordering::Relaxed)
                    {
                        break;
                    }
                    events::emit_simple(&ctx.db, event_type::RESUME, "Crawl devam ettiriliyor");
                    set_job_status(&ctx.db, &ctx.crawl_id, "running");
                    crate::control::set_actual(&ctx.db, crate::control::ACTUAL_CRAWLING);
                    idle_secs = 0;
                }

                // --- Tamamlanma kosullari ---
                let crawled = ctx.stats.pages_crawled.load(Ordering::Relaxed);
                if crawled >= ctx.max_pages {
                    break;
                }
                let counts = frontier::counts(&ctx.db, Some(&ctx.crawl_id));
                if counts.pending == 0 && ctx.stats.in_flight.load(Ordering::Relaxed) == 0 {
                    // Python discovery hala calisiyor olabilir -> bekle
                    let discovery_active = stats_get(&ctx.db, "discovery_active");
                    let waiting_discovery = discovery_active.as_deref() == Some(ctx.crawl_id.as_str());
                    if waiting_discovery {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        continue;
                    }
                    idle_secs += 1;
                    if idle_secs >= ctx.cfg.crawler.idle_exit_seconds {
                        events::emit_simple(
                            &ctx.db,
                            event_type::QUEUE_REMOVE,
                            "Frontier bosalpti, yeni URL gelmedi: crawl tamamlandi",
                        );
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
                idle_secs = 0;

                // --- Periyodik commit (bloklamayan kontrol) ---
                if last_commit_check.elapsed() >= commit_check_interval {
                    last_commit_check = Instant::now();
                    let since = ctx.since_commit.load(Ordering::Relaxed);
                    let since_time = ctx.last_commit.lock().unwrap().elapsed();
                    if since >= ctx.cfg.index.commit_every_docs
                        || (since > 0
                            && since_time.as_secs() >= ctx.cfg.index.commit_interval_secs)
                    {
                        if let Err(e) = ctx.indexer.commit() {
                            events::emit(
                                &ctx.db,
                                event_type::CRAWL_ERROR,
                                None,
                                None,
                                serde_json::json!({ "error": format!("commit hatasi: {e}") }),
                            );
                        } else {
                            ctx.since_commit.store(0, Ordering::Relaxed);
                            *ctx.last_commit.lock().unwrap() = Instant::now();
                        }
                    }
                }

                // --- Yeni URL al (global concurrency siniri) ---
                let permit = match global.clone().try_acquire_owned() {
                    Ok(p) => p,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                };
                match frontier::pop_best(&ctx.db, &ctx.crawl_id) {
                    Some(item) => {
                        #[cfg(debug_assertions)]
                        eprintln!(
                            "[ENGINE] pop {} (pending={}, inflight={})",
                            item.url,
                            counts.pending,
                            ctx.stats.in_flight.load(Ordering::Relaxed)
                        );
                        let ctx2 = ctx.clone();
                        // ONEMLI: in_flight sayacini spawn'dan ONCE artir.
                        // Task icinde artirilirsa engine task baslamadan 0
                        // gorebilir ve pause/stop erken tetiklenir (race).
                        ctx.stats.in_flight.fetch_add(1, Ordering::Relaxed);
                        tokio::spawn(async move {
                            let _permit = permit;
                            worker(ctx2, item).await;
                        });
                    }
                    None => {
                        drop(permit);
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
            Ok::<(), anyhow::Error>(())
        }
        .await;

        // --- Graceful kapanis ---
        let timeout = Duration::from_secs(ctx.cfg.shutdown_timeout_seconds);
        wait_in_flight_with_timeout(&ctx, timeout).await;
        let _ = ctx.indexer.commit();
        flush_handle.abort();
        let _ = flush_handle.await;
        events::enforce_cap(&ctx.db, ctx.cfg.events.max_events_in_memory);

        let cs = crate::control::get(&ctx.db);
        let final_status = if cs.desired == crate::control::DESIRED_STOP
            || ctx.force_stop.load(Ordering::Relaxed)
        {
            "stopped"
        } else {
            "completed"
        };
        finalize_job(&ctx.db, &ctx.crawl_id, final_status);
        if final_status == "stopped" {
            crate::control::set_actual(&ctx.db, crate::control::ACTUAL_STOPPED);
            events::emit_simple(&ctx.db, event_type::STOP, "CRAWL STOPPED");
        } else {
            crate::control::set_actual(&ctx.db, crate::control::ACTUAL_COMPLETED);
            events::emit_simple(&ctx.db, event_type::STOP, "CRAWL COMPLETED");
        }
        result
    }
}

async fn wait_in_flight(ctx: &Arc<Ctx>) {
    while ctx.stats.in_flight.load(Ordering::Relaxed) > 0 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_in_flight_with_timeout(ctx: &Arc<Ctx>, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while ctx.stats.in_flight.load(Ordering::Relaxed) > 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// ---------------------------------------------------------------------------
// Worker: tek bir URL'yi isle
// ---------------------------------------------------------------------------

async fn worker(ctx: Arc<Ctx>, item: FrontierItem) {
    #[cfg(debug_assertions)]
    let wt0 = std::time::Instant::now();
    let result = worker_inner(&ctx, &item).await;
    #[cfg(debug_assertions)]
    eprintln!(
        "[WORKER] bitti {} -> {:?} ({} ms)",
        item.url,
        result.as_ref().err().map(|e| e.to_string()),
        wt0.elapsed().as_millis()
    );
    if let Err(e) = result {
        events::emit(
            &ctx.db,
            event_type::CRAWL_ERROR,
            Some(&item.url),
            Some(&item.domain),
            serde_json::json!({ "error": e.to_string() }),
        );
    }
    ctx.stats.in_flight.fetch_sub(1, Ordering::Relaxed);
}

async fn worker_inner(ctx: &Arc<Ctx>, item: &FrontierItem) -> Result<()> {
    // Pause geldi: yeni istek baslatma, ogeyi geri koy
    if ctx.paused.load(Ordering::Relaxed) {
        frontier::requeue_for_retry(&ctx.db, item.id, item.retry_count, 0);
        return Ok(());
    }

    let url = Url::parse(&item.url)?;
    let origin = Url::parse(&format!(
        "{}://{}{}",
        url.scheme(),
        url.host_str().unwrap_or_default(),
        if let Some(p) = url.port() { format!(":{p}") } else { String::new() }
    ))?;
    #[cfg(debug_assertions)]
    eprintln!("[W.STEP] url parse ok: {}", item.url);

    let gate = ctx.gate(&item.domain);
    let _domain_permit = gate.sem.clone().acquire_owned().await?;
    #[cfg(debug_assertions)]
    eprintln!("[W.STEP] gate alindi: {}", item.domain);

    // Domain basina sayfa siniri: bu domain'in butcesi dolduysa ogeyi
    // taramadan kapat (buyuk bir site crawl butcesinin tamamini yemesin).
    // 0 = sinirsiz.
    //
    // ONEMLI: bu kontrol gate alindiktan SONRA yapilir. Oncesinde yapilirsa
    // ayni domain'in cok sayida worker'i cap kontrolunden gecip gate
    // semaforunda siraya girer; sirada bekleyenler sayaci asmis olurdu.
    // Gate'ten sonra en fazla per_domain_concurrency worker farkta olabilir.
    let domain_cap = ctx.cfg.crawler.max_pages_per_domain;
    if domain_cap > 0 {
        let already = ctx
            .domain_crawled
            .get(&item.domain)
            .map(|e| *e)
            .unwrap_or(0);
        if already >= domain_cap as u64 {
            frontier::mark_capped(&ctx.db, item.id);
            // Ayni domain'in diger pending ogelerini de topluca kapat:
            // tek tek pop edilip capped isaretlenmesinler.
            let closed = frontier::cap_domain(&ctx.db, &ctx.crawl_id, &item.domain);
            events::emit(
                &ctx.db,
                event_type::QUEUE_REMOVE,
                Some(&item.url),
                Some(&item.domain),
                serde_json::json!({
                    "reason": "domain sayfa siniri",
                    "limit": domain_cap,
                    "closed_pending": closed
                }),
            );
            return Ok(());
        }
    }

    // robots.txt
    let robots = ctx.robots_for(&origin, &item.domain).await;
    #[cfg(debug_assertions)]
    eprintln!("[W.STEP] robots cekildi: {:?}", robots.is_some());
    if let Some(r) = &robots {
        if !r.is_allowed(&url) {
            frontier::mark_robots(&ctx.db, item.id);
            ctx.stats.robots_blocked.fetch_add(1, Ordering::Relaxed);
            events::emit(
                &ctx.db,
                event_type::ROBOTS_BLOCKED,
                Some(&item.url),
                Some(&item.domain),
                serde_json::json!({ "reason": "robots.txt" }),
            );
            return Ok(());
        }
    }

    // Politeness: per-domain delay (robots crawl-delay ile birlikte)
    ctx.respect_delay(&gate, robots.as_ref().and_then(|r| r.crawl_delay_ms))
        .await;
    #[cfg(debug_assertions)]
    eprintln!("[W.STEP] delay uygulandi");

    // Su anki URL paneli
    {
        let mut cur = ctx.current.lock().unwrap();
        cur.url = item.url.clone();
        cur.domain = item.domain.clone();
        cur.depth = Some(item.depth);
        cur.priority = Some(item.priority);
        cur.http_status = None;
        cur.content_type = None;
        cur.response_bytes = None;
        cur.relevance_score = None;
    }

    events::emit(
        &ctx.db,
        event_type::CRAWL_START,
        Some(&item.url),
        Some(&item.domain),
        serde_json::json!({ "depth": item.depth, "priority": item.priority }),
    );

    let t0 = Instant::now();
    let outcome = ctx.fetcher.fetch_html(&url).await;
    #[cfg(debug_assertions)]
    eprintln!("[W.STEP] fetch bitti: {:?}", std::mem::discriminant(&outcome));
    let dur_ms = t0.elapsed().as_millis() as u32;
    ctx.stats.requests.fetch_add(1, Ordering::Relaxed);
    ctx.stats.latencies.lock().unwrap().push_back(dur_ms);
    if ctx.stats.latencies.lock().unwrap().len() > 500 {
        ctx.stats.latencies.lock().unwrap().pop_front();
    }

    match outcome {
        fetch::FetchOutcome::Html {
            final_url,
            status,
            content_type,
            body,
            body_bytes_read,
            redirects,
        } => {
            ctx.stats
                .bytes_downloaded
                .fetch_add(body_bytes_read, Ordering::Relaxed);
            if redirects > 0 {
                events::emit(
                    &ctx.db,
                    event_type::HTTP_REDIRECT,
                    Some(&item.url),
                    Some(&item.domain),
                    serde_json::json!({ "redirects": redirects, "final_url": final_url.as_str() }),
                );
            }
            events::emit(
                &ctx.db,
                event_type::CONTENT_ACCEPTED,
                Some(&item.url),
                Some(&item.domain),
                serde_json::json!({
                    "status_code": status,
                    "content_type": content_type,
                    "duration_ms": dur_ms,
                    "bytes": body_bytes_read
                }),
            );
            process_html(ctx.clone(), item, &url, final_url, status, content_type, body).await?;
        }
        fetch::FetchOutcome::Rejected {
            final_url,
            status,
            content_type,
            reason,
            redirects,
        } => {
            frontier::mark_rejected(&ctx.db, item.id, &reason);
            ctx.stats.rejected.fetch_add(1, Ordering::Relaxed);
            {
                let mut cur = ctx.current.lock().unwrap();
                cur.http_status = status;
                cur.content_type = content_type.clone();
            }
            events::emit(
                &ctx.db,
                event_type::CONTENT_REJECTED,
                Some(&final_url.as_str()),
                Some(&item.domain),
                serde_json::json!({
                    "reason": reason,
                    "content_type": content_type,
                    "status_code": status,
                    "redirects": redirects
                }),
            );
        }
        fetch::FetchOutcome::Failed {
            final_url,
            status,
            reason,
            retryable,
            redirects: _,
        } => {
            if retryable && item.retry_count < ctx.cfg.crawler.max_retries as i64 {
                let backoff = 2i64.pow(item.retry_count.clamp(0, 5) as u32 + 1);
                frontier::requeue_for_retry(&ctx.db, item.id, item.retry_count + 1, backoff);
                events::emit(
                    &ctx.db,
                    event_type::RETRY,
                    Some(&final_url.as_str()),
                    Some(&item.domain),
                    serde_json::json!({
                        "reason": reason,
                        "status_code": status,
                        "retry": item.retry_count + 1,
                        "backoff_secs": backoff
                    }),
                );
            } else {
                frontier::mark_error(&ctx.db, item.id, &reason);
                ctx.stats.failed.fetch_add(1, Ordering::Relaxed);
                events::emit(
                    &ctx.db,
                    event_type::CRAWL_ERROR,
                    Some(&final_url.as_str()),
                    Some(&item.domain),
                    serde_json::json!({ "reason": reason, "status_code": status }),
                );
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// HTML isleme: parse -> classify -> relevance -> dedupe -> index -> linkler
// ---------------------------------------------------------------------------

async fn process_html(
    ctx: Arc<Ctx>,
    item: &FrontierItem,
    _orig_url: &Url,
    final_url: Url,
    status: u16,
    content_type: String,
    body: Vec<u8>,
) -> Result<()> {
    events::emit(
        &ctx.db,
        event_type::PARSER_START,
        Some(&final_url.as_str()),
        Some(&item.domain),
        serde_json::json!({ "bytes": body.len() }),
    );

    // RAM'de parse; `body` bu fonksiyonin sonunda atilir (kalici HTML YOK)
    let html_text = parser::decode_html(&body, &content_type);
    drop(body);
    let parsed = parser::parse_html(&html_text, &final_url);
    #[cfg(debug_assertions)]
    eprintln!("[P.STEP] parse bitti: {}", parsed.title);

    events::emit(
        &ctx.db,
        event_type::PARSER_DONE,
        Some(&final_url.as_str()),
        Some(&item.domain),
        serde_json::json!({ "title": parsed.title, "links": parsed.links.len() }),
    );

    let site_type = classifier::classify(&parsed, final_url.as_str(), &item.domain);
    let rel_score = relevance::score_page(&ctx.strategy, &parsed, final_url.as_str(), &item.domain, &site_type);

    {
        let mut cur = ctx.current.lock().unwrap();
        cur.http_status = Some(status);
        cur.content_type = Some(content_type.clone());
        cur.relevance_score = Some(rel_score);
    }

    events::emit(
        &ctx.db,
        event_type::RELEVANCE_CALCULATED,
        Some(&final_url.as_str()),
        Some(&item.domain),
        serde_json::json!({ "score": rel_score, "site_type": site_type }),
    );

    // Dil
    let language = parsed
        .lang
        .clone()
        .unwrap_or_else(|| detect_language(&parsed.body_text));

    // Canonical URL (ayni host ise dokuman URL'si olarak kullan)
    let doc_url: String = match &parsed.canonical {
        Some(c) if c.host_str() == final_url.host_str() => c.to_string(),
        _ => final_url.to_string(),
    };

    // Icerik hash'i (normalize edilmis metinden; ham HTML asla saklanmaz)
    let norm_text: String = parsed.body_text.split_whitespace().collect::<Vec<_>>().join(" ");
    let hash = hex_sha256(norm_text.as_bytes());
    #[cfg(debug_assertions)]
    eprintln!("[P.STEP] hash hesaplandi");

    // Content duplicate kontrolu
    let existing: Option<(i64, String)> = {
        let conn = ctx.db.conn();
        conn.query_row(
            "SELECT id, url FROM docs WHERE content_hash = ?1",
            params![&hash],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .unwrap_or(None)
    };
    if let Some((existing_id, existing_url)) = existing {
        if existing_url == item.url {
            // Ayni URL, ayni icerik (onceki bir crawldan): dokuman zaten
            // indeksli ve guncel. Gercek duplicate degil — basarili
            // tamamlama say (tekrar crawl'lar "0 crawled" gorunmesin).
            {
                let conn = ctx.db.conn();
                let _ = conn.execute(
                    "UPDATE docs SET crawl_date = ?2, http_status = ?3,
                            content_type = ?4, crawl_id = ?5 WHERE id = ?1",
                    params![
                        existing_id,
                        unix_now(),
                        status as i64,
                        &content_type,
                        &ctx.crawl_id
                    ],
                );
            }
            frontier::mark_done(&ctx.db, item.id, status as i64, &content_type, &hash);
            ctx.stats.pages_crawled.fetch_add(1, Ordering::Relaxed);
            // Bu yol da bir HTTP isteği yaptigi icin domain butcesi harcar
            *ctx.domain_crawled.entry(item.domain.clone()).or_insert(0) += 1;
            {
                let conn = ctx.db.conn();
                let _ = conn.execute(
                    "UPDATE crawl_jobs SET pages_crawled = ?1, pages_indexed = ?2 WHERE crawl_id = ?3",
                    params![
                        ctx.stats.pages_crawled.load(Ordering::Relaxed) as i64,
                        ctx.stats.pages_indexed.load(Ordering::Relaxed) as i64,
                        ctx.crawl_id
                    ],
                );
            }
            events::emit(
                &ctx.db,
                event_type::CRAWL_SUCCESS,
                Some(&item.url),
                Some(&item.domain),
                serde_json::json!({ "note": "icerik degismedi, dokuman guncel" }),
            );
            return Ok(());
        }
        let conn = ctx.db.conn();
        let _ = conn.execute(
            "INSERT OR IGNORE INTO url_doc (url, doc_id) VALUES (?1, ?2)",
            params![item.url, existing_id],
        );
        drop(conn);
        frontier::mark_duplicate(&ctx.db, item.id);
        ctx.stats.duplicates.fetch_add(1, Ordering::Relaxed);
        events::emit(
            &ctx.db,
            event_type::DUPLICATE,
            Some(&item.url),
            Some(&item.domain),
            serde_json::json!({ "duplicate_of": existing_url }),
        );
        return Ok(());
    }

    // Relevance esigi
    if rel_score < ctx.cfg.min_relevance_score {
        frontier::mark_low_relevance(&ctx.db, item.id);
        ctx.stats.low_relevance.fetch_add(1, Ordering::Relaxed);
        events::emit(
            &ctx.db,
            event_type::CONTENT_REJECTED,
            Some(&final_url.as_str()),
            Some(&item.domain),
            serde_json::json!({
                "reason": format!("dusuk ilgi puani: {:.1} < {}", rel_score, ctx.cfg.min_relevance_score),
                "score": rel_score
            }),
        );
        return Ok(());
    }

    // Snippet (body'yi saklamadan uretilir)
    let snippet_terms: Vec<String> = ctx
        .strategy
        .target_terms
        .iter()
        .chain(ctx.strategy.location_terms.iter())
        .cloned()
        .collect();
    let snippet = parser::build_snippet(&parsed, &snippet_terms, 400);
    let now = unix_now();
    let h1_text = parsed.h1.join(" ");

    // docs satiri (yalnizca kucuk metadata)
    let doc_row_id: i64 = {
        let conn = ctx.db.conn();
        conn.query_row(
            "INSERT INTO docs (url, canonical_url, domain, title, description, snippet,
                language, site_type, country, region, city, crawl_date, content_hash,
                http_status, content_type, crawl_depth, relevance_score, crawl_id)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)
             ON CONFLICT(url) DO UPDATE SET
                title=excluded.title, description=excluded.description, snippet=excluded.snippet,
                language=excluded.language, site_type=excluded.site_type,
                country=excluded.country, region=excluded.region, city=excluded.city,
                crawl_date=excluded.crawl_date, content_hash=excluded.content_hash,
                http_status=excluded.http_status, content_type=excluded.content_type,
                crawl_depth=excluded.crawl_depth, relevance_score=excluded.relevance_score,
                crawl_id=excluded.crawl_id
             RETURNING id",
            params![
                doc_url,
                parsed.canonical.as_ref().map(|c| c.as_str()),
                item.domain,
                parsed.title,
                parsed.description,
                snippet,
                language,
                site_type,
                ctx.strategy_target("country"),
                region_of(&ctx),
                city_of(&ctx),
                now,
                hash,
                status as i64,
                content_type,
                item.depth as i64,
                rel_score,
                ctx.crawl_id
            ],
            |r| r.get(0),
        )?
    };
    {
        let conn = ctx.db.conn();
        let _ = conn.execute(
            "INSERT OR IGNORE INTO url_doc (url, doc_id) VALUES (?1, ?2)",
            params![item.url, doc_row_id],
        );
        let _ = conn.execute(
            "INSERT INTO domains (domain, pages, last_crawl) VALUES (?1, 1, ?2)
             ON CONFLICT(domain) DO UPDATE SET pages = pages + 1, last_crawl = ?2",
            params![item.domain, now],
        );
    }

    // Tantivy'ye yaz
    #[cfg(debug_assertions)]
    eprintln!("[P.STEP] docs insert oncesi");
    events::emit(
        &ctx.db,
        event_type::INDEX_START,
        Some(&doc_url),
        Some(&item.domain),
        serde_json::json!({ "doc_id": doc_row_id }),
    );
    let url_text = format!(
        "{} {}",
        doc_url.replace(&['/', ':', '.', '-', '_', '?', '=', '&', '#'][..], " "),
        item.domain.replace('.', " ")
    );
    let country = ctx.strategy_target("country");
    let region = region_of(&ctx);
    let city = city_of(&ctx);
    ctx.indexer.add_doc(&DocMeta {
        doc_id: doc_row_id as u64,        url: &doc_url,
        url_text,
        title: &parsed.title,
        description: &parsed.description,
        body_text: &parsed.body_text,
        h1_text: &h1_text,
        snippet: &snippet,
        domain: &item.domain,
        language: &language,
        site_type: &site_type,
        country: country.as_deref().unwrap_or(""),
        region: region.as_deref().unwrap_or(""),
        city: city.as_deref().unwrap_or(""),
        crawl_date: now,
        relevance: rel_score,
    })?;
    #[cfg(debug_assertions)]
    eprintln!("[P.STEP] add_doc bitti");
    events::emit(
        &ctx.db,
        event_type::INDEX_DONE,
        Some(&doc_url),
        Some(&item.domain),
        serde_json::json!({
            "doc_id": doc_row_id,
            "title": parsed.title,
            "relevance": rel_score,
            "site_type": site_type
        }),
    );

    ctx.stats.pages_indexed.fetch_add(1, Ordering::Relaxed);
    ctx.since_commit.fetch_add(1, Ordering::Relaxed);
    ctx.stats.pages_crawled.fetch_add(1, Ordering::Relaxed);
    // Domain butcesi sayaci (max_pages_per_domain kontrolu icin)
    *ctx.domain_crawled.entry(item.domain.clone()).or_insert(0) += 1;
    {
        let conn = ctx.db.conn();
        let _ = conn.execute(
            "UPDATE crawl_jobs SET pages_crawled = ?1, pages_indexed = ?2 WHERE crawl_id = ?3",
            params![
                ctx.stats.pages_crawled.load(Ordering::Relaxed) as i64,
                ctx.stats.pages_indexed.load(Ordering::Relaxed) as i64,
                ctx.crawl_id
            ],
        );
    }

    // ---- Recursive link keşfi ----
    if item.depth < ctx.max_depth {
        let mut pushes: Vec<PushItem> = Vec::new();
        let mut ext_filtered = 0usize;
        let mut scope_filtered = 0usize;
        for link in &parsed.links {
            if link.nofollow {
                continue;
            }
            let Ok(u) = Url::parse(&link.url) else { continue };
            let Some(nu) = urlnorm::normalize(&u) else { continue };
            // Medya/arşiv bağlantıları parse edilir ama kuyruğa GİRMEZ
            if urlnorm::has_blocked_extension(&nu) {
                ext_filtered += 1;
                continue;
            }
            let Some(domain) = urlnorm::registrable_domain(&nu) else { continue };
            if ctx.strategy.blocked_domains.iter().any(|d| fold(d) == fold(&domain)) {
                continue;
            }
            let priority = relevance::compute_priority(
                &ctx.strategy,
                nu.as_str(),
                &domain,
                item.depth + 1,
                "link",
                None,
                &link.anchor,
            );
            // Query-aware crawling: alakasiz CROSS-DOMAIN linkleri ele.
            // Ayni domain'in alt sayfalari her zaman kabul edilir (bir isletme
            // sitesinin kendi sayfalari kapsam disi degildir).
            let same_domain = domain == item.domain;
            if !same_domain
                && ctx.strategy.scope() == "LOCAL"
                && priority < ctx.strategy.min_link_priority
            {
                scope_filtered += 1;
                continue;
            }
            pushes.push(PushItem {
                url: nu.to_string(),
                domain,
                priority,
                depth: item.depth + 1,
                source: "link".into(),
                crawl_id: ctx.crawl_id.clone(),
                geo_lat: None,
                geo_lon: None,
                // Kesif zinciri: bu link hangi sayfadan bulundu?
                referrer: Some(final_url.to_string()),
            });
        }
        if ext_filtered > 0 {
            events::emit(
                &ctx.db,
                event_type::CONTENT_REJECTED,
                Some(&final_url.as_str()),
                Some(&item.domain),
                serde_json::json!({
                    "reason": "uzanti filtresi (jpg/png/mp4/pdf/zip/...)",
                    "count": ext_filtered
                }),
            );
        }
        if scope_filtered > 0 {
            events::emit(
                &ctx.db,
                event_type::QUEUE_REMOVE,
                Some(&final_url.as_str()),
                Some(&item.domain),
                serde_json::json!({
                    "reason": "kapsam disi link elendi (dusuk oncelik)",
                    "count": scope_filtered
                }),
            );
        }
        if !pushes.is_empty() {
            #[cfg(debug_assertions)]
            eprintln!("[P.STEP] push_many oncesi: {} aday", pushes.len());
            let added = frontier::push_many(&ctx.db, &pushes);
            #[cfg(debug_assertions)]
            eprintln!("[P.STEP] push_many bitti: +{}", added);
            if added > 0 {
                ctx.stats.discovered.fetch_add(added as u64, Ordering::Relaxed);
                {
                    // ONEMLI: guard bu blokta dusmeli; events::emit ayni
                    // mutex'i tekrar kilitlemeye calisir (self-deadlock).
                    let conn = ctx.db.conn();
                    let _ = conn.execute(
                        "UPDATE crawl_jobs SET discovered_urls = discovered_urls + ?1 WHERE crawl_id = ?2",
                        params![added as i64, ctx.crawl_id],
                    );
                }
                events::emit(
                    &ctx.db,
                    event_type::QUEUE_ADD,
                    Some(&final_url.as_str()),
                    Some(&item.domain),
                    serde_json::json!({ "count": added }),
                );
            }
        }
    }

    // Sayfa basariyla islendi: frontier ogesini tamamlandi olarak isaretle
    frontier::mark_done(&ctx.db, item.id, status as i64, &content_type, &hash);

    events::emit(
        &ctx.db,
        event_type::CRAWL_SUCCESS,
        Some(&final_url.as_str()),
        Some(&item.domain),
        serde_json::json!({
            "status_code": status,
            "content_type": content_type,
            "duration_ms": 0,
        }),
    );
    Ok(())
}

// Yardimcilar ---------------------------------------------------------------

impl Ctx {
    fn strategy_target(&self, key: &str) -> Option<String> {
        match key {
            "country" => country_of_strategy(&self.strategy),
            _ => None,
        }
    }
}

fn country_of_strategy(strategy: &Strategy) -> Option<String> {
    // stratejide ulke bilgisi location_terms'ten cikarilamaz; Python tarafinda
    // interpreted bilgisi crawl_jobs.interpreted icinde. Basit yol: boş birak,
    // Python search istegi filtreleri kullanir.
    let _ = strategy;
    None
}

fn region_of(ctx: &Ctx) -> Option<String> {
    ctx.strategy.target_regions.first().cloned()
}

fn city_of(ctx: &Ctx) -> Option<String> {
    ctx.strategy.location_terms.first().cloned()
}

fn hex_sha256(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    let out = h.finalize();
    let mut s = String::with_capacity(64);
    for b in out {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

fn job_pages_crawled(db: &Db, crawl_id: &str) -> u64 {
    let conn = db.conn();
    conn.query_row(
        "SELECT pages_crawled FROM crawl_jobs WHERE crawl_id = ?1",
        params![crawl_id],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0) as u64
}

pub fn set_job_status(db: &Db, crawl_id: &str, status: &str) {
    let conn = db.conn();
    let _ = conn.execute(
        "UPDATE crawl_jobs SET status = ?1 WHERE crawl_id = ?2",
        params![status, crawl_id],
    );
}

fn finalize_job(db: &Db, crawl_id: &str, status: &str) {
    let conn = db.conn();
    let _ = conn.execute(
        "UPDATE crawl_jobs SET status = ?1, ended_at = ?2 WHERE crawl_id = ?3",
        params![status, unix_now(), crawl_id],
    );
}

pub fn stats_get(db: &Db, key: &str) -> Option<String> {
    let conn = db.conn();
    conn.query_row(
        "SELECT value FROM stats WHERE key = ?1",
        params![key],
        |r| r.get(0),
    )
    .optional()
    .unwrap_or(None)
}

fn stats_set(db: &Db, key: &str, value: &str) {
    let conn = db.conn();
    let _ = conn.execute(
        "INSERT INTO stats (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    );
}

#[derive(Serialize)]
struct LiveStats {
    crawl_id: String,
    pages_crawled: u64,
    pages_indexed: u64,
    failed: u64,
    rejected: u64,
    duplicates: u64,
    robots_blocked: u64,
    low_relevance: u64,
    discovered: u64,
    requests: u64,
    bytes_downloaded: u64,
    in_flight: usize,
    avg_latency_ms: u32,
    pages_per_min: f64,
    requests_per_min: f64,
    elapsed_secs: u64,
    current: CurrentPanel,
}

fn flush_stats(ctx: &Arc<Ctx>, db: &Db) {
    let latencies = ctx.stats.latencies.lock().unwrap();
    let avg = if latencies.is_empty() {
        0
    } else {
        (latencies.iter().sum::<u32>() / latencies.len() as u32) as u32
    };
    drop(latencies);
    let started = ctx.stats.started.lock().unwrap().unwrap_or_else(Instant::now);
    let elapsed = started.elapsed().as_secs_f64().max(0.001);
    let s = LiveStats {
        crawl_id: ctx.crawl_id.clone(),
        pages_crawled: ctx.stats.pages_crawled.load(Ordering::Relaxed),
        pages_indexed: ctx.stats.pages_indexed.load(Ordering::Relaxed),
        failed: ctx.stats.failed.load(Ordering::Relaxed),
        rejected: ctx.stats.rejected.load(Ordering::Relaxed),
        duplicates: ctx.stats.duplicates.load(Ordering::Relaxed),
        robots_blocked: ctx.stats.robots_blocked.load(Ordering::Relaxed),
        low_relevance: ctx.stats.low_relevance.load(Ordering::Relaxed),
        discovered: ctx.stats.discovered.load(Ordering::Relaxed),
        requests: ctx.stats.requests.load(Ordering::Relaxed),
        bytes_downloaded: ctx.stats.bytes_downloaded.load(Ordering::Relaxed),
        in_flight: ctx.stats.in_flight.load(Ordering::Relaxed),
        avg_latency_ms: avg,
        pages_per_min: ctx.stats.pages_crawled.load(Ordering::Relaxed) as f64 / elapsed * 60.0,
        requests_per_min: ctx.stats.requests.load(Ordering::Relaxed) as f64 / elapsed * 60.0,
        elapsed_secs: elapsed as u64,
        current: ctx.current.lock().unwrap().clone(),
    };
    stats_set(db, "live_stats", &serde_json::to_string(&s).unwrap_or_default());
}

/// Yeni bir Ctx olustur (serve supervisor ve CLI crawl kullanir).
pub fn build_ctx(
    db: Db,
    cfg: Config,
    indexer: Arc<Indexer>,
    fetcher: Arc<Fetcher>,
    crawl_id: String,
    strategy: Strategy,
    max_pages: u64,
) -> Arc<Ctx> {
    let max_depth = strategy.max_depth.unwrap_or(cfg.crawler.max_depth);
    let max_pages = strategy.max_pages.unwrap_or(max_pages as usize).max(1) as u64;
    Arc::new(Ctx {
        db,
        cfg,
        indexer,
        fetcher,
        crawl_id,
        strategy,
        max_pages,
        max_depth,
        stats: Arc::new(EngineStats::default()),
        current: Mutex::new(CurrentPanel::default()),
        gates: DashMap::new(),
        robots_cache: DashMap::new(),
        force_stop: Arc::new(AtomicBool::new(false)),
        paused: Arc::new(AtomicBool::new(false)),
        domain_crawled: DashMap::new(),
        since_commit: AtomicUsize::new(0),
        last_commit: Mutex::new(Instant::now()),
    })
}
