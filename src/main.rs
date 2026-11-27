//! ATILLA ARAMA - Rust daemon + CLI
//!
//! Komutlar:
//!   atilla-search init
//!   atilla-search serve
//!   atilla-search crawl [--max-pages N] [--query Q] [--seed URL]
//!   atilla-search discover --url URL
//!   atilla-search search "Samsun döner"
//!   atilla-search status | stats | pause | resume | stop
//!   atilla-search clean-temp

use atilla_search::*;
use anyhow::Result;
use clap::{Parser, Subcommand};
use config::Config;
use db::Db;
use rusqlite::OptionalExtension;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Parser)]
#[command(
    name = "atilla-search",
    version,
    about = "Atilla Arama - mini web arama motoru (crawler + Tantivy index)"
)]
struct Cli {
    /// Yapilandirma dosyasi (varsayilan: config/default.toml)
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Dizinleri, veritabanini ve indeksi olustur
    Init,
    /// Daemon'u baslat (crawler + search HTTP API)
    Serve,
    /// Tek seferlik crawl (daemon olmadan)
    Crawl {
        #[arg(long)]
        max_pages: Option<usize>,
        #[arg(long)]
        max_depth: Option<usize>,
        /// Dogal dil sorgusu (basit strateji cikarimi Rust tarafinda yapilir)
        #[arg(long)]
        query: Option<String>,
        /// Baslangic URL'i
        #[arg(long)]
        seed: Option<String>,
    },
    /// Bir sitenin sitemap/robots.txt'sinden URL keşfi yapip frontier'a ekler
    Discover {
        #[arg(long)]
        url: String,
        #[arg(long, default_value = "200")]
        max_urls: usize,
    },
    /// Indekste ara
    Search {
        query: String,
        #[arg(long, default_value = "1")]
        page: usize,
    },
    /// Mevcut kontrol durumunu ve istatistikleri goster
    Status,
    /// Istatistik ozeti (frontier, index, disk)
    Stats,
    /// Aktif crawl'i duraklat
    Pause,
    /// Duraklatilan crawl'i devam ettir
    Resume,
    /// Aktif crawl'i durdur
    Stop,
    /// Gecici dosyalari temizle
    CleanTemp,
}

fn load_config(path: Option<&PathBuf>) -> Result<Config> {
    let p = path.cloned().or_else(|| {
        std::env::var("ATILLA_CONFIG")
            .ok()
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .or_else(|| {
                let default = PathBuf::from("config/default.toml");
                default.exists().then_some(default)
            })
    });
    Config::load(p.as_deref())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let cfg = load_config(cli.config.as_ref())?;

    match cli.command {
        Commands::Init => {
            std::fs::create_dir_all(&cfg.data_dir)?;
            std::fs::create_dir_all(cfg.index_dir())?;
            std::fs::create_dir_all(cfg.log_dir())?;
            std::fs::create_dir_all(cfg.temp_dir())?;
            let db = Db::open(&cfg.db_path())?;
            let _ = Arc::new(indexer::Indexer::open(
                &cfg.index_dir(),
                true,
                cfg.index.writer_heap_mb,
            )?);
            println!("Veri dizini : {}", cfg.data_dir.display());
            println!("SQLite      : {}", cfg.db_path().display());
            println!("Tantivy     : {}", cfg.index_dir().display());
            let _ = db;
            println!("Hazir.");
            Ok(())
        }

        Commands::Serve => {
            std::fs::create_dir_all(&cfg.data_dir)?;
            logging::init(&cfg.log_dir());
            let db = Db::open(&cfg.db_path())?;
            let indexer = Arc::new(indexer::Indexer::open(
                &cfg.index_dir(),
                true,
                cfg.index.writer_heap_mb,
            )?);
            serve::run(cfg, db, indexer).await
        }

        Commands::Crawl {
            max_pages,
            max_depth,
            query,
            seed,
        } => {
            std::fs::create_dir_all(&cfg.data_dir)?;
            logging::init(&cfg.log_dir());
            let db = Db::open(&cfg.db_path())?;
            let indexer = Arc::new(indexer::Indexer::open(
                &cfg.index_dir(),
                true,
                cfg.index.writer_heap_mb,
            )?);
            let fetcher = serve::build_fetcher(&cfg);

            // Strateji: --query verildiyse Rust tarafinda basit cikarim,
            // yoksa mevcut son pending/interrupted job devam eder.
            let crawl_id = if query.is_some() || seed.is_some() {
                let (strategy, interpretation) = rust_query_strategy(
                    query.as_deref(),
                    seed.as_deref(),
                    max_pages,
                    max_depth,
                );
                let id = format!("crawl_{}", chrono::Utc::now().format("%Y%m%d_%H%M%S"));
                {
                    let conn = db.conn();
                    conn.execute(
                        "INSERT INTO crawl_jobs (crawl_id, query, interpreted, strategy, status, max_pages, started_at)
                         VALUES (?1, ?2, ?3, ?4, 'running', ?5, ?6)",
                        rusqlite::params![
                            id,
                            query.clone().or_else(|| seed.clone()).unwrap_or_default(),
                            serde_json::to_string(&interpretation)?,
                            serde_json::to_string(&strategy)?,
                            max_pages.unwrap_or(cfg.crawler.max_pages) as i64,
                            db::unix_now()
                        ],
                    )?;
                }
                // tohum URL'leri frontier'a ekle
                if let Some(s) = &seed {
                    if let Some(nu) = urlnorm::normalize_str(s) {
                        if let Ok(pu) = url::Url::parse(&nu) {
                            let domain = urlnorm::registrable_domain(&pu).unwrap_or_default();
                            frontier::push_many(
                                &db,
                                &[models::PushItem {
                                    url: nu,
                                    domain,
                                    priority: 100.0,
                                    depth: 0,
                                    source: "seed".into(),
                                    crawl_id: id.clone(),
                                    geo_lat: None,
                                    geo_lon: None,
                                    referrer: None,
                                }],
                            );
                        }
                    }
                }
                id
            } else {
                // devam edilebilir job ara
                let conn = db.conn();
                let existing: Option<String> = conn
                    .query_row(
                        "SELECT crawl_id FROM crawl_jobs WHERE status IN ('pending','interrupted')
                         ORDER BY rowid DESC LIMIT 1",
                        [],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                match existing {
                    Some(id) => {
                        println!("Onceki crawl devam ettiriliyor: {id}");
                        crawler::set_job_status(&db, &id, "running");
                        id
                    }
                    None => {
                        anyhow::bail!("Crawl job bulunamadi. --query veya --seed verin.");
                    }
                }
            };

            control::set_desired(&db, control::DESIRED_RUN);

            // CTRL+C -> kalici STOP
            let ctrl_db = db.clone();
            tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    logging::info("CTRL+C: graceful STOP");
                    control::set_desired(&ctrl_db, control::DESIRED_STOP);
                }
            });

            // job stratejisini tekrar oku (build_ctx icin)
            let (strategy_json, job_max_pages) = {
                let conn = db.conn();
                conn.query_row(
                    "SELECT COALESCE(strategy,'{}'), max_pages FROM crawl_jobs WHERE crawl_id = ?1",
                    rusqlite::params![crawl_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                )
                .map_err(|e| anyhow::anyhow!("{e}"))?
            };
            let strategy: models::Strategy = serde_json::from_str(&strategy_json)?;
            let ctx = crawler::build_ctx(
                db.clone(),
                cfg.clone(),
                indexer.clone(),
                fetcher,
                crawl_id.clone(),
                strategy,
                job_max_pages.max(1) as u64,
            );
            crawler::CrawlEngine::run(ctx.clone()).await?;
            let counts = frontier::counts(&db, Some(&crawl_id));
            println!(
                "\nCrawl bitti: {} sayfa, {} indekslenmis, {} bekliyor, {} reddedildi, {} hata",
                ctx.stats.pages_crawled.load(std::sync::atomic::Ordering::Relaxed),
                ctx.stats.pages_indexed.load(std::sync::atomic::Ordering::Relaxed),
                counts.pending,
                counts.rejected,
                counts.error
            );
            Ok(())
        }

        Commands::Discover { url, max_urls } => {
            std::fs::create_dir_all(&cfg.data_dir)?;
            let db = Db::open(&cfg.db_path())?;
            let fetcher = serve::build_fetcher(&cfg);
            let origin = serve::parse_origin(&url)?;
            println!("Sitemap kesfi: {}", origin);
            let urls = discovery::discover_sitemap_urls(
                &fetcher,
                &origin,
                max_urls,
                3,
                std::time::Duration::from_secs(cfg.discovery.sitemap_timeout_seconds),
            )
            .await;
            println!("{} URL bulundu", urls.len());
            let crawl_id = format!("crawl_{}", chrono::Utc::now().format("%Y%m%d_%H%M%S"));
            let mut items = vec![];
            for u in urls {
                if let Some(nu) = urlnorm::normalize_str(&u) {
                    if let Ok(pu) = url::Url::parse(&nu) {
                        if urlnorm::has_blocked_extension(&pu) {
                            continue;
                        }
                        let domain = urlnorm::registrable_domain(&pu).unwrap_or_default();
                        items.push(models::PushItem {
                            url: nu,
                            domain,
                            priority: 50.0,
                            depth: 0,
                            source: "sitemap".into(),
                            crawl_id: crawl_id.clone(),
                            geo_lat: None,
                            geo_lon: None,
                            referrer: None,
                        });
                    }
                }
            }
            let n = frontier::push_many(&db, &items);
            println!("{} URL frontier'a eklendi (dedupe sonrasi)", n);
            events::emit(
                &db,
                events::event_type::DISCOVERY,
                Some(&url),
                None,
                serde_json::json!({ "source": "sitemap", "added": n }),
            );
            Ok(())
        }

        Commands::Search { query, page } => serve::cli_search(&cfg, &query, page),

        Commands::Status => {
            let db = Db::open(&cfg.db_path())?;
            let cs = control::get(&db);
            println!("Kontrol   : istenen={} guncel={}", cs.desired, cs.actual);
            let job: Option<(String, String, String, i64, i64)> = {
                let conn = db.conn();
                conn.query_row(
                    "SELECT crawl_id, query, status, pages_crawled, pages_indexed
                     FROM crawl_jobs ORDER BY rowid DESC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(|e| anyhow::anyhow!("{e}"))?
            };
            if let Some((id, q, status, pc, pi)) = job {
                println!("Son job   : {id} [{status}] '{q}'");
                println!("            {pc} sayfa, {pi} indeksli");
            } else {
                println!("Son job   : yok");
            }
            let counts = frontier::counts(&db, None);
            println!(
                "Frontier  : {} toplam, {} bekliyor, {} bitti, {} reddedildi, {} hata",
                counts.total, counts.pending, counts.done, counts.rejected, counts.error
            );
            Ok(())
        }

        Commands::Stats => {
            let db = Db::open(&cfg.db_path())?;
            let indexer = indexer::Indexer::open(&cfg.index_dir(), false, 0)?;
            let counts = frontier::counts(&db, None);
            let docs: i64 = {
                let conn = db.conn();
                conn.query_row("SELECT COUNT(*) FROM docs", [], |r| r.get(0))
                    .unwrap_or(0)
            };
            let db_size = std::fs::metadata(cfg.db_path()).map(|m| m.len()).unwrap_or(0);
            let index_size = dir_size(&cfg.index_dir());
            println!("Index dokuman sayisi : {}", indexer.num_docs());
            println!("docs tablosu         : {}", docs);
            println!(
                "Frontier             : {} toplam / {} bekliyor",
                counts.total, counts.pending
            );
            println!("SQLite boyut         : {}", human(db_size));
            println!("Tantivy boyut        : {}", human(index_size));
            println!("Ham HTML diskte      : 0 B (asla yazilmaz)");
            Ok(())
        }

        Commands::Pause => {
            let db = Db::open(&cfg.db_path())?;
            control::set_desired(&db, control::DESIRED_PAUSE);
            events::emit_simple(&db, events::event_type::PAUSE, "CLI: PAUSE istendi");
            println!("PAUSE istendi. Aktif istekler tamamlanacak, durum kaydedilecek.");
            Ok(())
        }

        Commands::Resume => {
            let db = Db::open(&cfg.db_path())?;
            // durdurulmus/interrupted job'u devam ettirilebilir yap
            let conn = db.conn();
            let updated = conn.execute(
                "UPDATE crawl_jobs SET status = 'pending' WHERE status IN ('paused','interrupted','stopped')
                 AND rowid = (SELECT MAX(rowid) FROM crawl_jobs WHERE status IN ('paused','interrupted','stopped'))",
                [],
            )?;
            drop(conn);
            control::set_desired(&db, control::DESIRED_RUN);
            events::emit_simple(&db, events::event_type::RESUME, "CLI: RESUME istendi");
            println!("RESUME istendi. ({} job devam ettirilebilir yapildi)", updated);
            Ok(())
        }

        Commands::Stop => {
            let db = Db::open(&cfg.db_path())?;
            control::set_desired(&db, control::DESIRED_STOP);
            events::emit_simple(&db, events::event_type::STOP, "CLI: STOP istendi");
            println!("STOP istendi. Graceful kapanis: commit + frontier kaydi yapilacak.");
            Ok(())
        }

        Commands::CleanTemp => {
            let t = cfg.temp_dir();
            if t.exists() {
                std::fs::remove_dir_all(&t)?;
                std::fs::create_dir_all(&t)?;
            }
            println!("Gecici dizin temizlendi: {}", t.display());
            Ok(())
        }
    }
}

/// CLI icin basit strateji cikarimi (Python Query Engine'in yalgin hali).
/// Sadece CLI tek basinayken kullanilir; API uzerinden calisirken Python
/// tarafindaki tam Query Engine gecerlidir.
fn rust_query_strategy(
    query: Option<&str>,
    seed: Option<&str>,
    max_pages: Option<usize>,
    max_depth: Option<usize>,
) -> (models::Strategy, models::Interpretation) {
    // Kucuk yerel sozluk: Samsun ilceleri + buyuk sehirler
    const CITIES: &[&str] = &[
        "samsun", "atakum", "ilkadım", "canik", "tekkeköy", "bafra", "çarşamba",
        "terme", "vezirköprü", "alaçam", "19 mayıs", "havza", "ladik", "kavak",
        "salıpazarı", "ayvacık", "asarcık", "yakakent", "hamburg", "berlin",
        "münchen", "istanbul", "ankara", "izmir", "bursa", "trabzon", "ordu",
        "amasya", "çorum", "sinop",
    ];
    let mut interpretation = models::Interpretation {
        language: "auto".into(),
        scope: "TOPICAL".into(),
        ..Default::default()
    };
    let mut strategy = models::Strategy {
        seed_sources: vec!["discovered_links".into()],
        ..Default::default()
    };

    if let Some(q) = query {
        let tokens = textnorm::tokenize(q);
        let mut loc_terms = vec![];
        let mut topic = vec![];
        for t in &tokens {
            let mut matched = false;
            for c in CITIES {
                if t.starts_with(c) || c.starts_with(t.as_str()) && t.chars().count() >= 4 {
                    loc_terms.push(c.to_string());
                    matched = true;
                    break;
                }
            }
            if !matched && !textnorm::is_stopword(t) {
                topic.push(t.clone());
            }
        }
        let has_city = !loc_terms.is_empty();
        interpretation.topic = topic.clone();
        interpretation.city = loc_terms.first().cloned();
        interpretation.scope = if has_city { "LOCAL".into() } else { "GLOBAL".into() };
        interpretation.intent = if has_city {
            "local_business_search".into()
        } else {
            "informational_search".into()
        };
        strategy.target_terms = topic;
        strategy.location_terms = loc_terms;
        strategy.scope = Some(if has_city { "LOCAL".into() } else { "GLOBAL".into() });
        if has_city {
            strategy.min_link_priority = 15.0;
        } else {
            strategy.min_link_priority = 5.0;
        }
    }
    if let Some(_s) = seed {
        strategy.seed_sources.push("seed".into());
    }
    strategy.max_pages = max_pages;
    strategy.max_depth = max_depth;
    (strategy, interpretation)
}

fn dir_size(path: &std::path::Path) -> u64 {
    let mut total = 0;
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                total += dir_size(&p);
            } else if let Ok(m) = e.metadata() {
                total += m.len();
            }
        }
    }
    total
}

fn human(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    if bytes >= GB {
        format!("{:.2} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.2} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{} B", bytes)
    }
}
