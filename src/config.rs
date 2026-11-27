use anyhow::{Context, Result};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub data_dir: PathBuf,
    pub server_host: String,
    pub server_port: u16,
    pub mode: String,
    pub min_relevance_score: f64,
    pub max_results_per_domain: usize,
    pub max_results: usize,
    pub shutdown_timeout_seconds: u64,
    pub index: IndexConfig,
    pub crawler: CrawlerConfig,
    pub events: EventsConfig,
    pub discovery: DiscoveryConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct IndexConfig {
    pub writer_heap_mb: usize,
    pub index_positions: bool,
    pub commit_every_docs: usize,
    pub commit_interval_secs: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct CrawlerConfig {
    pub max_pages: usize,
    pub max_depth: usize,
    pub max_html_response_mb: u64,
    pub global_concurrency: usize,
    pub per_domain_concurrency: usize,
    pub request_delay_ms: u64,
    pub request_timeout_seconds: u64,
    pub max_redirects: u32,
    pub max_retries: u32,
    /// Bir domain'in tek crawl'da tarayabileceği maksimum sayfa sayısı.
    /// Büyük bir site (100+ sayfalı kurumsal site) crawl bütcesini
    /// yemesin diye; arama zamanındaki domain çeşitliliğiyle tamamlar.
    /// 0 = sınırsız.
    pub max_pages_per_domain: usize,
    /// Frontier bosalirsa ve yeni URL gelmezse crawl bu kadar saniye sonra
    /// tamamlanir (yavas discovery kaynaklari icin bekleme suresi).
    pub idle_exit_seconds: u64,
    pub respect_robots: bool,
    /// SADECE TEST ICIN: 127.0.0.1 gibi private adreslere baglanmaya izin ver.
    /// Uretimde daima false olmali (SSRF korumasi).
    pub allow_private_hosts: bool,
    pub store_raw_html: bool,
    pub store_body: bool,
    pub store_images: bool,
    pub store_videos: bool,
    pub store_audio: bool,
    pub store_pdfs: bool,
    pub store_archives: bool,
    pub user_agent: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct EventsConfig {
    pub max_events_in_memory: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DiscoveryConfig {
    pub overpass_endpoints: Vec<String>,
    pub overpass_timeout_seconds: u64,
    pub overpass_max_results: usize,
    pub commoncrawl_collinfo_url: String,
    pub commoncrawl_timeout_seconds: u64,
    pub commoncrawl_max_urls: usize,
    pub sitemap_max_urls_per_domain: usize,
    pub sitemap_timeout_seconds: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("data"),
            server_host: "127.0.0.1".into(),
            server_port: 8900,
            mode: "samsun".into(),
            min_relevance_score: 5.0,
            max_results_per_domain: 2,
            max_results: 100,
            shutdown_timeout_seconds: 30,
            index: IndexConfig::default(),
            crawler: CrawlerConfig::default(),
            events: EventsConfig::default(),
            discovery: DiscoveryConfig::default(),
        }
    }
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self {
            writer_heap_mb: 64,
            index_positions: false,
            commit_every_docs: 50,
            commit_interval_secs: 10,
        }
    }
}

impl Default for CrawlerConfig {
    fn default() -> Self {
        Self {
            max_pages: 1000,
            max_depth: 3,
            max_html_response_mb: 2,
            global_concurrency: 32,
            per_domain_concurrency: 2,
            request_delay_ms: 1000,
            request_timeout_seconds: 15,
            max_redirects: 5,
            max_retries: 3,
            max_pages_per_domain: 50,
            idle_exit_seconds: 60,
            respect_robots: true,
            allow_private_hosts: false,
            store_raw_html: false,
            store_body: false,
            store_images: false,
            store_videos: false,
            store_audio: false,
            store_pdfs: false,
            store_archives: false,
            user_agent: "AtillaSearch/0.1".into(),
        }
    }
}

impl Default for EventsConfig {
    fn default() -> Self {
        Self {
            max_events_in_memory: 5000,
        }
    }
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            overpass_endpoints: vec!["https://overpass-api.de/api/interpreter".into()],
            overpass_timeout_seconds: 20,
            overpass_max_results: 300,
            commoncrawl_collinfo_url: "https://index.commoncrawl.org/collinfo.json".into(),
            commoncrawl_timeout_seconds: 25,
            commoncrawl_max_urls: 2000,
            sitemap_max_urls_per_domain: 1000,
            sitemap_timeout_seconds: 15,
        }
    }
}

impl Config {
    /// Varsayilan degerlerle yukle; opsiyonel TOML dosyasi ile uste yaz.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let mut cfg = Config::default();
        if let Some(p) = path {
            let text = fs::read_to_string(p)
                .with_context(|| format!("yapilandirma dosyasi okunamadi: {}", p.display()))?;
            let file_cfg: Config = toml::from_str(&text)
                .with_context(|| format!("yapilandirma ayristirilamadi: {}", p.display()))?;
            cfg = file_cfg;
        }
        // Depolama kapalari guvenlik icin daima false zorlanir:
        // bu proje Ham HTML / medya dosyalarini asla kalici saklamaz.
        cfg.crawler.store_raw_html = false;
        cfg.crawler.store_body = false;
        cfg.crawler.store_images = false;
        cfg.crawler.store_videos = false;
        cfg.crawler.store_audio = false;
        cfg.crawler.store_pdfs = false;
        cfg.crawler.store_archives = false;
        Ok(cfg)
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("atilla.sqlite")
    }
    pub fn index_dir(&self) -> PathBuf {
        self.data_dir.join("index")
    }
    pub fn log_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }
    pub fn temp_dir(&self) -> PathBuf {
        self.data_dir.join("temp")
    }
}
