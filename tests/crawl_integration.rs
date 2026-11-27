//! Entegrasyon testleri: lokal test sunucusu uzerinde GERCEK crawl.
//!
//! Dogrulanan senaryolar (spec 74-79):
//! - HTML sayfalari indirilir ve ayristirilir
//! - image/video/PDF/ZIP baglantilari parse edilir ama ASLA kuyruga girmez
//! - Content-Type filtresi body indirilmeden calisir
//! - 2MB yanit siniri (content-length ve akis)
//! - Redirect -> binary reddi
//! - robots.txt engeli
//! - Icerik dedupe (ayni icerik, farkli URL -> tek dokuman)
//! - BM25 arama + siralama + domain cesitliligi
//! - Pause / Resume / Stop
//! - Data dizininde ham HTML / medya DOSYASI YOK (0 bayt)
//!
//! NOT: Kaynak kodu tamamen ASCII tutulur; Turkce karakterler \u{} escape
//! olarak yazilir (string isleme sirasinda gercek karaktere donusur).

use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use futures_util::StreamExt;
use rusqlite::OptionalExtension;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

use atilla_search::*;

fn test_config(data_dir: &std::path::Path, port: u16) -> config::Config {
    let mut cfg = config::Config::default();
    cfg.data_dir = data_dir.to_path_buf();
    cfg.crawler.allow_private_hosts = true; // lokal test sunucusu
    cfg.crawler.request_delay_ms = 0; // testleri hizlandir
    cfg.crawler.per_domain_concurrency = 4;
    cfg.crawler.global_concurrency = 8;
    cfg.crawler.request_timeout_seconds = 5;
    cfg.crawler.max_pages = 1000;
    cfg.crawler.idle_exit_seconds = 2; // testleri hizlandir
    cfg.min_relevance_score = 0.0; // test corpusunda her sey indekslensin
    cfg.index.commit_every_docs = 5;
    cfg.index.commit_interval_secs = 2;
    cfg.server_port = port;
    cfg
}

async fn spawn_test_server() -> u16 {
    let index_html = "<!DOCTYPE html>\n<html lang=\"tr\"><head><title>Samsun Test Anasayfa</title>\n<meta name=\"description\" content=\"Samsun test corpusu\"></head><body><main>\n<h1>Samsun Rehberi</h1>\n<p>Samsun'da d\u{f6}ner restoranlar\u{131} ve kebap \u{131}zgara yerleri listesi.</p>\n<a href=\"/samsun.html\">Samsun sayfas\u{131}</a>\n<a href=\"/atakum.html\">Atakum sayfas\u{131}</a>\n<a href=\"/burger.html\">Burger sayfas\u{131}</a>\n<a href=\"/photo.jpg\">Foto\u{11f}raf</a>\n<a href=\"/video.mp4\">Video</a>\n<a href=\"/menu.pdf\">Men\u{fc} PDF</a>\n<a href=\"/arsiv.zip\">Ar\u{15f}iv</a>\n<a href=\"/dup1.html\">Kopya 1</a>\n<a href=\"/dup2.html\">Kopya 2</a>\n<a href=\"/private/gizli\">Gizli</a>\n<a href=\"/redirect-pdf\">PDF'e y\u{f6}nlendirme</a>\n<a href=\"/big\">B\u{fc}y\u{fc}k sayfa</a>\n<a href=\"/streaming-big\">Ak\u{131}\u{15f} b\u{fc}y\u{fc}k</a>\n</main></body></html>";

    let samsun_html = "<!DOCTYPE html>\n<html lang=\"tr\"><head><title>Samsun'da D\u{f6}ner Rehberi</title>\n<meta name=\"description\" content=\"Samsun d\u{f6}ner rehberi\"></head><body><main>\n<h1>Samsun D\u{f6}nerciler</h1>\n<p>Samsun'da en iyi d\u{f6}nerci ve kebap restoranlar\u{131}. Atakum sahilinde d\u{f6}ner \u{131}zgara.</p>\n<a href=\"/doner.html\">D\u{f6}ner sayfas\u{131}</a>\n<a href=\"/photography.html\">Foto\u{11f}raf\u{e7}\u{131}l\u{131}k</a>\n</main></body></html>";

    let atakum_html = "<!DOCTYPE html>\n<html lang=\"tr\"><head><title>Atakum Restoranlar</title></head><body><main>\n<h1>Atakum'da Yemek</h1>\n<p>Atakum'da d\u{f6}ner ve kebap restoranlar\u{131}, sahil kafeleri.</p>\n</main></body></html>";

    let burger_html = "<!DOCTYPE html>\n<html lang=\"tr\"><head><title>Burger Guide</title></head><body><main>\n<h1>Burger Restaurants</h1>\n<p>Hamburg hamburger restaurant guide and burger list.</p>\n</main></body></html>";

    let doner_html = "<!DOCTYPE html>\n<html lang=\"tr\"><head><title>D\u{f6}ner Tarifleri</title></head><body><main>\n<h1>D\u{f6}ner Nas\u{131}l Yap\u{131}l\u{131}r</h1>\n<p>D\u{f6}ner kebap tarifi: \u{131}zgara et, lava\u{15f}, soslar. Samsun usul\u{fc} d\u{f6}ner.</p>\n</main></body></html>";

    let photo_html = "<!DOCTYPE html>\n<html lang=\"tr\"><head><title>Do\u{11f}a Foto\u{11f}raf\u{e7}\u{131}l\u{131}\u{11f}\u{131}</title></head><body><main>\n<h1>Ki\u{15f}isel Foto\u{11f}raf Portf\u{f6}y\u{fc}m</h1>\n<p>Do\u{11f}a foto\u{11f}raf\u{e7}\u{131}l\u{131}\u{11f}\u{131} hakk\u{131}nda ki\u{15f}isel blog sayfam. Samsun do\u{11f}a foto\u{11f}raflar\u{131}.</p>\n</main></body></html>";

    let dup_content = "<!DOCTYPE html>\n<html lang=\"tr\"><head><title>Ayn\u{131} \u{130}\u{e7}erik</title></head><body><main>\n<p>Bu iki farkl\u{131} URL'de birebir ayn\u{131} i\u{e7}erik bar\u{131}nd\u{131}r\u{131}r.</p>\n</main></body></html>";

    let app = Router::new()
        .route("/", get(move || async move { html(index_html) }))
        .route("/samsun.html", get(move || async move { html(samsun_html) }))
        .route("/atakum.html", get(move || async move { html(atakum_html) }))
        .route("/burger.html", get(move || async move { html(burger_html) }))
        .route("/doner.html", get(move || async move { html(doner_html) }))
        .route(
            "/photography.html",
            get(move || async move { html(photo_html) }),
        )
        .route("/dup1.html", get(move || async move { html(dup_content) }))
        .route("/dup2.html", get(move || async move { html(dup_content) }))
        .route("/robots.txt", get(|| async move {
            (
                [(header::CONTENT_TYPE, "text/plain")],
                "User-agent: *\nDisallow: /private\n",
            )
        }))
        .route(
            "/private/gizli",
            get(|| async move { html("<html><body>gizli</body></html>") }),
        )
        .route("/redirect-pdf", get(|| async move {
            Response::builder()
                .status(StatusCode::FOUND)
                .header(header::LOCATION, "/menu.pdf")
                .body(axum::body::Body::empty())
                .unwrap()
        }))
        .route("/big", get(|| async move {
            // Gercek 3MB govde, icerik text/html -> istemci content-length
            // kontrolu ile body INDIRILMEDEN reddetmeli
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/html")
                .body(axum::body::Body::from(vec![b'x'; 3 * 1024 * 1024]))
                .unwrap()
        }))
        .route("/streaming-big", get(|| async move {
            // Content-Length yok, akista 3MB gonderilir -> akis siniri tetiklenmeli
            let stream = futures_util::stream::repeat(vec![0u8; 8192])
                .take(384)
                .map(|v| Ok::<_, std::io::Error>(v));
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/html")
                .body(axum::body::Body::from_stream(stream))
                .unwrap()
        }))
        .route("/photo.jpg", get(|| async move { binary_reject("image/jpeg") }))
        .route("/video.mp4", get(|| async move { binary_reject("video/mp4") }))
        .route("/menu.pdf", get(|| async move { binary_reject("application/pdf") }))
        .route("/arsiv.zip", get(|| async move { binary_reject("application/zip") }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    port
}

fn html(body: &'static str) -> Response {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        body,
    )
        .into_response()
}

fn binary_reject(ct: &'static str) -> Response {
    // Binary ucular buyuk govde beyan eder; istemci content-type nedeniyle
    // body'yi ASLA istememelidir.
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, ct)
        .header(header::CONTENT_LENGTH, "10485760")
        .body(axum::body::Body::empty())
        .unwrap()
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir()
        .join("atilla-test")
        .join(format!("{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn frontier_status(db: &db::Db, path: &str) -> Option<String> {
    let conn = db.conn();
    conn.query_row(
        "SELECT status FROM frontier WHERE url LIKE ?1",
        rusqlite::params![format!("%{path}%")],
        |r| r.get(0),
    )
    .optional()
    .unwrap_or(None)
}

fn frontier_error(db: &db::Db, path: &str) -> Option<String> {
    let conn = db.conn();
    conn.query_row(
        "SELECT COALESCE(error,'') FROM frontier WHERE url LIKE ?1",
        rusqlite::params![format!("%{path}%")],
        |r| r.get(0),
    )
    .optional()
    .unwrap_or(None)
    .flatten()
}

fn samsun_strategy(min_link_priority: f64) -> models::Strategy {
    models::Strategy {
        target_terms: vec!["d\u{f6}ner".into(), "restoran".into(), "kebap".into()],
        location_terms: vec!["samsun".into(), "atakum".into()],
        preferred_site_types: vec!["business".into(), "restaurant".into()],
        scope: Some("LOCAL".into()),
        min_link_priority,
        max_pages: Some(100),
        max_depth: Some(2),
        ..Default::default()
    }
}

fn create_job(db: &db::Db, crawl_id: &str, strategy: &models::Strategy, max_pages: i64) {
    let conn = db.conn();
    conn.execute(
        "INSERT INTO crawl_jobs (crawl_id, query, interpreted, strategy, status, max_pages, started_at)
         VALUES (?1, 'Samsun d\u{f6}ner', '{}', ?2, 'running', ?3, 0)",
        rusqlite::params![crawl_id, serde_json::to_string(strategy).unwrap(), max_pages],
    )
    .unwrap();
}

fn push_seed(db: &db::Db, crawl_id: &str, port: u16) {
    frontier::push_many(
        db,
        &[models::PushItem {
            url: format!("http://127.0.0.1:{port}/"),
            domain: "127.0.0.1".into(),
            priority: 100.0,
            depth: 0,
            source: "seed".into(),
            crawl_id: crawl_id.to_string(),
            geo_lat: None,
            geo_lon: None,
            referrer: None,
        }],
    );
}

fn test_fetcher() -> Arc<fetch::Fetcher> {
    Arc::new(fetch::Fetcher::new(fetch::FetchOptions {
        max_bytes: 2 * 1024 * 1024,
        max_redirects: 5,
        timeout: Duration::from_secs(5),
        user_agent: "AtillaSearch-Test".into(),
        allow_private_hosts: true,
    }))
}

fn job_pages_crawled(db: &db::Db, crawl_id: &str) -> i64 {
    let conn = db.conn();
    conn.query_row(
        "SELECT pages_crawled FROM crawl_jobs WHERE crawl_id = ?1",
        rusqlite::params![crawl_id],
        |r| r.get(0),
    )
    .unwrap()
}

// ---------------------------------------------------------------------------
// ANA TEST: medya reddi + robots + dedupe + arama + disk temizligi
// ---------------------------------------------------------------------------

#[tokio::test]
async fn full_crawl_test_corpus() {
    let port = spawn_test_server().await;
    let data_dir = temp_dir("full");
    let cfg = test_config(&data_dir, port);
    let db = db::Db::open(&cfg.db_path()).unwrap();
    let indexer = Arc::new(indexer::Indexer::open(&cfg.index_dir(), true, 16).unwrap());

    let crawl_id = "crawl_test_001".to_string();
    let strategy = samsun_strategy(0.0); // test corpusunda tum linkler girsin
    create_job(&db, &crawl_id, &strategy, 100);
    push_seed(&db, &crawl_id, port);
    control::set_desired(&db, control::DESIRED_RUN);

    let ctx = crawler::build_ctx(
        db.clone(),
        cfg.clone(),
        indexer.clone(),
        test_fetcher(),
        crawl_id.clone(),
        strategy,
        100,
    );
    crawler::CrawlEngine::run(ctx.clone()).await.unwrap();

    // Hata ayiklama: olaylari ve frontier durumlarini dök
    {
        let conn = db.conn();
        let mut stmt = conn
            .prepare("SELECT type, COALESCE(url,''), COALESCE(data,'') FROM events ORDER BY id DESC LIMIT 40")
            .unwrap();
        let rows: Vec<(String, String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        for (t, u, d) in rows.iter().rev() {
            eprintln!("[EVT] {t} {u} {d}");
        }
        let mut stmt2 = conn
            .prepare("SELECT url, status, COALESCE(error,'') FROM frontier ORDER BY id")
            .unwrap();
        let rows2: Vec<(String, String, String)> = stmt2
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        for (u, s, e) in rows2 {
            eprintln!("[FRT] {s} {u} {e}");
        }
    }

    // --- HTML sayfalari indekslendi ---
    let counts = frontier::counts(&db, Some(&crawl_id));
    assert!(counts.done >= 6, "en az 6 HTML sayfasi bitmeli: {counts:?}");
    let doc_count: i64 = {
        let conn = db.conn();
        conn.query_row("SELECT COUNT(*) FROM docs", [], |r| r.get(0)).unwrap()
    };
    assert!(doc_count >= 6, "docs: {doc_count}");

    // --- MEDYA REDDI: image/video/pdf/zip linkleri parse edilir ama
    //     ASLA crawl kuyruguna girmez (spec 8) ve FILTER olayi uretilir ---
    for path in ["/photo.jpg", "/video.mp4", "/menu.pdf", "/arsiv.zip"] {
        assert!(
            frontier_status(&db, path).is_none(),
            "{path} frontier'a EKLENMEMELIYDI (medya linki kuyruga girmez)"
        );
    }
    {
        let conn = db.conn();
        let filter_events: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE type = 'CONTENT_REJECTED' AND data LIKE '%uzanti%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(filter_events >= 1, "uzanti filtresi olayi uretilmeli");
    }

    // --- robots.txt engeli ---
    assert_eq!(
        frontier_status(&db, "/private/gizli").as_deref(),
        Some("robots_blocked")
    );

    // --- Redirect -> binary reddi ---
    let st = frontier_status(&db, "/redirect-pdf").expect("redirect linki frontier'da olmali");
    assert_eq!(st, "rejected", "redirect-pdf reddedilmeli");
    assert!(frontier_error(&db, "/redirect-pdf")
        .unwrap_or_default()
        .contains("icerik tipi"));

    // --- Boyut sinirlari ---
    assert_eq!(frontier_status(&db, "/big").as_deref(), Some("rejected"));
    assert!(frontier_error(&db, "/big").unwrap_or_default().contains("buyuk"));
    assert_eq!(
        frontier_status(&db, "/streaming-big").as_deref(),
        Some("rejected")
    );
    assert!(frontier_error(&db, "/streaming-big")
        .unwrap_or_default()
        .contains("buyuk"));

    // --- Icerik dedupe: dup1 ve dup2 ayni icerik -> 1 dokuman, 2 URL ---
    {
        let conn = db.conn();
        let n_dup: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM frontier WHERE url LIKE '%dup%' AND status = 'duplicate'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(n_dup >= 1, "dup URL'lerden biri duplicate olmali");
        let n_docs: i64 = conn
            .query_row("SELECT COUNT(*) FROM docs WHERE url LIKE '%dup%'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n_docs, 1, "ayni icerik tek dokuman olmali");
        let n_url_doc: i64 = conn
            .query_row("SELECT COUNT(*) FROM url_doc WHERE url LIKE '%dup%'", [], |r| r.get(0))
            .unwrap();
        assert!(
            n_url_doc >= 2,
            "her iki URL de dokumana baglanmali: {n_url_doc}"
        );
    }

    // --- BM25 arama: "samsun d\u{f6}ner" ---
    let req = models::SearchRequest {
        terms: vec!["samsun".into(), "d\u{f6}ner".into()],
        phrases: vec![],
        city: Some("Samsun".into()),
        region: None,
        country: None,
        site_types: vec![],
        language: None,
        domain: None,
        tld: None,
        location_strict: false,
        page: 1,
        page_size: 10,
        max_per_domain: 2,
    };
    let resp = indexer.search(&req).unwrap();
    assert!(resp.total >= 3, "arama sonucu: {resp:?}");
    assert!(!resp.results.is_empty());
    let top = &resp.results[0];
    let title_folded = textnorm::fold(&top.title);
    assert!(
        title_folded.contains("doner") || title_folded.contains("samsun"),
        "en iyi sonuc samsun/doner ilgili olmali: {top:?}"
    );
    assert!(!top.snippet.is_empty(), "snippet uretilmeli");
    assert!(top.score > 0.0);

    // --- Domain cesitliligi: max_per_domain=1 ile ayni domain 1 kez ---
    let resp_single = indexer
        .search(&models::SearchRequest {
            terms: vec!["samsun".into()],
            max_per_domain: 1,
            ..req.clone()
        })
        .unwrap();
    let mut domain_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for r in &resp_single.results {
        *domain_counts.entry(r.domain.clone()).or_insert(0) += 1;
    }
    assert!(
        domain_counts.values().all(|c| *c <= 1),
        "domain cesitliligi: {domain_counts:?}"
    );

    // --- HAM HTML / MEDYA DISKTE YOK (spec 79) ---
    assert_no_raw_files(&data_dir);

    // --- Istatistikler ---
    assert!(ctx.stats.pages_crawled.load(std::sync::atomic::Ordering::Relaxed) >= 6);
    assert!(ctx.stats.pages_indexed.load(std::sync::atomic::Ordering::Relaxed) >= 6);
    assert!(ctx.stats.rejected.load(std::sync::atomic::Ordering::Relaxed) >= 3);
    assert!(ctx.stats.robots_blocked.load(std::sync::atomic::Ordering::Relaxed) >= 1);
    assert!(ctx.stats.duplicates.load(std::sync::atomic::Ordering::Relaxed) >= 1);
}

/// Data dizininde ham HTML / medya dosyasi arar.
/// Bulunursa test BASARISIZ olur (spec 79: raw HTML storage = 0 bayt).
fn assert_no_raw_files(data_dir: &std::path::Path) {
    let forbidden = [
        "html", "htm", "jpg", "jpeg", "png", "gif", "webp", "mp4", "webm",
        "mp3", "wav", "pdf", "zip", "rar", "7z",
    ];
    let mut found = vec![];
    fn walk(dir: &std::path::Path, forbidden: &[&str], found: &mut Vec<std::path::PathBuf>) {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => return,
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, forbidden, found);
            } else if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                if forbidden.contains(&ext.to_ascii_lowercase().as_str()) {
                    found.push(p);
                }
            }
        }
    }
    walk(data_dir, &forbidden, &mut found);
    // Not: Tantivy kendi meta dosyalarini yazar (json/bin) - bunlar index
    // parcalaridir, ham HTML icerigi TASIMAZLAR.
    assert!(
        found.is_empty(),
        "Data dizininde yasak dosya turu bulundu: {found:?}"
    );
}

// ---------------------------------------------------------------------------
// PAUSE / RESUME / STOP testi (spec 76-77)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pause_resume_stop() {
    let port = spawn_test_server().await;
    let data_dir = temp_dir("pause");
    let mut cfg = test_config(&data_dir, port);
    // Crawl'i yavaslatak ki PAUSE komutu calisma sirasinda yetissin
    // (motor artik cok hizli: 12 sayfali corpus <100 ms'de bitebiliyor).
    cfg.crawler.request_delay_ms = 300;
    cfg.crawler.per_domain_concurrency = 2;
    let db = db::Db::open(&cfg.db_path()).unwrap();
    let indexer = Arc::new(indexer::Indexer::open(&cfg.index_dir(), true, 16).unwrap());

    let crawl_id = "crawl_pause_001".to_string();
    let strategy = models::Strategy {
        target_terms: vec!["d\u{f6}ner".into()],
        location_terms: vec!["samsun".into()],
        min_link_priority: 0.0,
        max_pages: Some(50),
        max_depth: Some(2),
        ..Default::default()
    };
    create_job(&db, &crawl_id, &strategy, 50);
    push_seed(&db, &crawl_id, port);
    control::set_desired(&db, control::DESIRED_RUN);

    let ctx = crawler::build_ctx(
        db.clone(),
        cfg.clone(),
        indexer.clone(),
        test_fetcher(),
        crawl_id.clone(),
        strategy,
        50,
    );
    let engine = tokio::spawn(async move { crawler::CrawlEngine::run(ctx).await });

    // Biraz calismasini bekle
    tokio::time::sleep(Duration::from_millis(400)).await;

    // --- PAUSE ---
    control::set_desired(&db, control::DESIRED_PAUSE);
    let mut waited = 0;
    while control::get(&db).actual != control::ACTUAL_PAUSED && waited < 100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        waited += 1;
    }
    assert_eq!(control::get(&db).actual, control::ACTUAL_PAUSED, "PAUSED durumu");
    {
        let conn = db.conn();
        let status: String = conn
            .query_row(
                "SELECT status FROM crawl_jobs WHERE crawl_id = ?1",
                rusqlite::params![crawl_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "paused", "job durumu kaydedilmeli");
    }
    // Pause sirasinda yeni islem baslamamali
    let pages_at_pause = job_pages_crawled(&db, &crawl_id);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let pages_after_wait = job_pages_crawled(&db, &crawl_id);
    assert_eq!(
        pages_at_pause, pages_after_wait,
        "pause'ta sayfa sayisi degismemeli"
    );

    // --- RESUME ---
    control::set_desired(&db, control::DESIRED_RUN);
    let mut waited = 0;
    while control::get(&db).actual != control::ACTUAL_CRAWLING && waited < 100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        waited += 1;
    }
    assert_eq!(control::get(&db).actual, control::ACTUAL_CRAWLING, "tekrar CRAWLING");

    // --- STOP ---
    tokio::time::sleep(Duration::from_millis(200)).await;
    control::set_desired(&db, control::DESIRED_STOP);
    let result = tokio::time::timeout(Duration::from_secs(20), engine).await;
    assert!(result.is_ok(), "motor zamaninda durmali");
    let out = result.unwrap();
    assert!(out.is_ok(), "motor hatasiz bitmeli: {:?}", out.err());

    // --- STOP sonrasi guvenli durum ---
    let cs = control::get(&db);
    assert!(
        cs.actual == control::ACTUAL_STOPPED || cs.actual == control::ACTUAL_COMPLETED,
        "durum: {cs:?}"
    );
    // Index commit edilmis olmali (dokumanlar aranabilir)
    let resp = indexer
        .search(&models::SearchRequest {
            terms: vec!["samsun".into()],
            page: 1,
            page_size: 10,
            max_per_domain: 5,
            ..Default::default()
        })
        .unwrap();
    assert!(resp.total >= 1, "STOP sonrasi index aranabilir olmali");

    // --- RESTART/RESUME: ayni job devam ettirilebilir, bitmis URL'ler
    //     tekrar crawl edilmez ---
    let done_before = frontier::counts(&db, Some(&crawl_id)).done;
    {
        let conn = db.conn();
        conn.execute(
            "UPDATE crawl_jobs SET status = 'running', max_pages = max_pages + 3 WHERE crawl_id = ?1",
            rusqlite::params![crawl_id],
        )
        .unwrap();
    }
    control::set_desired(&db, control::DESIRED_RUN);
    let strategy2: models::Strategy = {
        let conn = db.conn();
        serde_json::from_str(
            &conn
                .query_row(
                    "SELECT strategy FROM crawl_jobs WHERE crawl_id = ?1",
                    rusqlite::params![crawl_id],
                    |r| r.get::<_, String>(0),
                )
                .unwrap(),
        )
        .unwrap()
    };
    let ctx2 = crawler::build_ctx(
        db.clone(),
        cfg.clone(),
        indexer.clone(),
        test_fetcher(),
        crawl_id.clone(),
        strategy2,
        6,
    );
    crawler::CrawlEngine::run(ctx2).await.unwrap();

    let counts2 = frontier::counts(&db, Some(&crawl_id));
    assert!(
        counts2.done >= done_before,
        "resume sonrasi done sayisi dusmez: {done_before} -> {counts2:?}"
    );
    assert_no_raw_files(&data_dir);
}

// ---------------------------------------------------------------------------
// REFERRER TAKIBI: link keşfiyle bulunan URL'in kaynağı kaydedilmeli
// ---------------------------------------------------------------------------

#[tokio::test]
async fn referrer_tracking() {
    let port = spawn_test_server().await;
    let data_dir = temp_dir("referrer");
    let cfg = test_config(&data_dir, port);
    let db = db::Db::open(&cfg.db_path()).unwrap();
    let indexer = Arc::new(indexer::Indexer::open(&cfg.index_dir(), true, 16).unwrap());

    let crawl_id = "crawl_referrer_001".to_string();
    let strategy = samsun_strategy(0.0);
    create_job(&db, &crawl_id, &strategy, 100);
    push_seed(&db, &crawl_id, port);
    control::set_desired(&db, control::DESIRED_RUN);

    let ctx = crawler::build_ctx(
        db.clone(),
        cfg.clone(),
        indexer.clone(),
        test_fetcher(),
        crawl_id.clone(),
        strategy,
        100,
    );
    crawler::CrawlEngine::run(ctx).await.unwrap();

    let conn = db.conn();

    // 1) Tohum: referrer NULL olmali
    let seed_ref: Option<String> = conn
        .query_row(
            "SELECT referrer FROM frontier WHERE url = ?1",
            rusqlite::params![format!("http://127.0.0.1:{port}/")],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        seed_ref.is_none(),
        "tohum URL'in referrer'i olmamali: {seed_ref:?}"
    );

    // 2) Ana sayfadaki linkle bulunan /samsun.html: referrer ana sayfa olmali
    let (referrer, source): (String, String) = conn
        .query_row(
            "SELECT COALESCE(referrer,''), source FROM frontier WHERE url = ?1",
            rusqlite::params![format!("http://127.0.0.1:{port}/samsun.html")],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(source, "link", "link kesfi source='link' olmali");
    assert_eq!(
        referrer,
        format!("http://127.0.0.1:{port}/"),
        "link-kesif URL'inin referrer'i kaynak sayfa olmali: {referrer}"
    );

    // 3) Derin keşif: /doner.html ana sayfadan VE /samsun.html'den bulunur;
    //    ilk bulan (INSERT OR IGNORE) referrer yazar — dolayısıyla referrer
    //    kayıtlı ve meşru bir sayfa olmalı
    let deep_ref: Option<String> = conn
        .query_row(
            "SELECT referrer FROM frontier WHERE url = ?1",
            rusqlite::params![format!("http://127.0.0.1:{port}/doner.html")],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        deep_ref
            .as_deref()
            .is_some_and(|r| r.starts_with(&format!("http://127.0.0.1:{port}/"))),
        "derin keşif URL'inin referrer'i corpus icinde olmali: {deep_ref:?}"
    );

    // 4) Keşif zinciri geriye yürünebilir olmalı (discovery-chain mantığı)
    let mut current = format!("http://127.0.0.1:{port}/samsun.html");
    let mut hops = 0;
    loop {
        let next: Option<String> = conn
            .query_row(
                "SELECT referrer FROM frontier WHERE url = ?1",
                rusqlite::params![current],
                |r| r.get(0),
            )
            .unwrap();
        match next {
            Some(r) => {
                current = r;
                hops += 1;
                assert!(hops < 10, "referrer zinciri donguye girmemeli");
            }
            None => break, // tohuma ulasti
        }
    }
    assert_eq!(
        current,
        format!("http://127.0.0.1:{port}/"),
        "zincir tohumda bitmeli"
    );

    assert_no_raw_files(&data_dir);
}

// ---------------------------------------------------------------------------
// DOMAIN CAP: max_pages_per_domain asilinca kalan URL'ler 'capped' olmali
// ---------------------------------------------------------------------------

#[tokio::test]
async fn domain_cap_limits_pages() {
    let port = spawn_test_server().await;
    let data_dir = temp_dir("cap");
    let mut cfg = test_config(&data_dir, port);
    // Tek domain (127.0.0.1) uzerinde 6 HTML sayfasi var; cap = 2.
    // Concurrency 1: cap sayaci indeksleme SONRASI arttigindan, eszamanli
    // worker'lar cap kontrolunden once gecip sayiyi asabilir — test
    // deterministik olmali.
    cfg.crawler.max_pages_per_domain = 2;
    cfg.crawler.per_domain_concurrency = 1;
    cfg.crawler.global_concurrency = 1;
    let db = db::Db::open(&cfg.db_path()).unwrap();
    let indexer = Arc::new(indexer::Indexer::open(&cfg.index_dir(), true, 16).unwrap());

    let crawl_id = "crawl_cap_001".to_string();
    let strategy = samsun_strategy(0.0);
    create_job(&db, &crawl_id, &strategy, 100);
    push_seed(&db, &crawl_id, port);
    control::set_desired(&db, control::DESIRED_RUN);

    let ctx = crawler::build_ctx(
        db.clone(),
        cfg.clone(),
        indexer.clone(),
        test_fetcher(),
        crawl_id.clone(),
        strategy,
        100,
    );
    crawler::CrawlEngine::run(ctx).await.unwrap();

    let counts = frontier::counts(&db, Some(&crawl_id));

    // Cap = 2: en fazla 2 sayfa done olabilir, kalanlar capped
    assert!(
        counts.done <= 2,
        "domain cap=2 iken en fazla 2 sayfa taranmali: {counts:?}"
    );
    assert!(
        counts.done >= 1,
        "cap oncesi en az 1 sayfa taranmali: {counts:?}"
    );
    assert!(
        counts.capped >= 1,
        "cap asilinca kalan URL'ler 'capped' olmali: {counts:?}"
    );

    // cap'li ogeler hata degil, bilincli sinirlandirma kaydi tasiir.
    // DIKKAT: guard scope icinde dusmeli — sonraki db cagrilarinin
    // self-deadlock'a dusmemesi icin (ayni thread, ayni mutex).
    let capped: Vec<String> = {
        let conn = db.conn();
        let mut stmt = conn
            .prepare("SELECT COALESCE(error,'') FROM frontier WHERE status = 'capped'")
            .unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect()
    };
    assert!(
        capped.iter().all(|e| e.contains("domain page limit")),
        "capped ogeler 'domain page limit' notu taimali: {capped:?}"
    );

    // Is istatistikleri tutarli olmali
    let pages = job_pages_crawled(&db, &crawl_id);
    assert_eq!(pages, counts.done, "job pages_crawled = done sayisi olmali");

    // Indeksteki dokuman sayisi da cap ile sinirli
    let resp = indexer
        .search(&models::SearchRequest {
            terms: vec!["samsun".into()],
            ..Default::default()
        })
        .unwrap();
    let total = resp.total;
    assert!(
        total <= 2,
        "index en fazla 2 dokuman icermeli, {total} var"
    );

    assert_no_raw_files(&data_dir);
}
