//! Paylasilan veri modelleri: sorgu yorumu, crawl stratejisi, frontier ogeleri,
//! arama istegi/yaniti. Rust ve Python tarafindan ayni JSON sekilleri kullanilir.

use serde::{Deserialize, Serialize};

/// Kullanici sorgusunun yorumlanmis hali (Query Engine ciktisi).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Interpretation {
    pub intent: String,
    pub topic: Vec<String>,
    pub country: Option<String>,
    pub region: Option<String>,
    pub city: Option<String>,
    pub site_type: Vec<String>,
    pub language: String,
    pub tld_filter: Vec<String>,
    pub scope: String,
    #[serde(default)]
    pub geo_required: bool,
    /// Sorgu belirsizse sorulacak tek soru (None = belirsiz degil)
    #[serde(default)]
    pub clarification: Option<String>,
}

/// Crawler stratejisi: kullanici arama sorgusu ile crawler oncelik terimleri
/// ayni sey degildir; bu yapi crawl tarafini yonetler.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Strategy {
    #[serde(default)]
    pub seed_sources: Vec<String>,
    #[serde(default)]
    pub target_regions: Vec<String>,
    /// Crawler oncelik terimleri (arama sorgusundan genisletilmis)
    #[serde(default)]
    pub target_terms: Vec<String>,
    /// Konum terimleri (sehir/ilce/ad)
    #[serde(default)]
    pub location_terms: Vec<String>,
    #[serde(default)]
    pub preferred_site_types: Vec<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub tld_filter: Vec<String>,
    pub max_depth: Option<usize>,
    pub max_pages: Option<usize>,
    /// GLOBAL | LOCAL | TOPICAL
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub blocked_domains: Vec<String>,
    /// Cross-domain link keşfi kapısı: LOCAL kapsamda bu puanin altindaki
    /// yeni linkler frontier'a eklenmez.
    #[serde(default = "default_min_link_priority")]
    pub min_link_priority: f64,
}

fn default_min_link_priority() -> f64 {
    15.0
}

impl Strategy {
    pub fn scope(&self) -> &str {
        self.scope.as_deref().unwrap_or("TOPICAL")
    }
}

/// Frontier'a eklenecek URL adayi.
#[derive(Debug, Clone)]
pub struct PushItem {
    pub url: String,
    pub domain: String,
    pub priority: f64,
    pub depth: usize,
    pub source: String,
    pub crawl_id: String,
    pub geo_lat: Option<f64>,
    pub geo_lon: Option<f64>,
    /// Bu URL hangi sayfadan kesfedildi? (link keşfi icin kaynak sayfa;
    /// tohumlarda None. Kesif zincirini geriye dogru takip etmeyi saglar.)
    pub referrer: Option<String>,
}

/// Frontier'dan cekilen oge.
#[derive(Debug, Clone)]
pub struct FrontierItem {
    pub id: i64,
    pub url: String,
    pub domain: String,
    pub priority: f64,
    pub depth: usize,
    pub retry_count: i64,
}

/// Arama istegi (FastAPI -> Rust daemon /search).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SearchRequest {
    pub terms: Vec<String>,
    #[serde(default)]
    pub phrases: Vec<String>,
    pub city: Option<String>,
    pub region: Option<String>,
    pub country: Option<String>,
    #[serde(default)]
    pub site_types: Vec<String>,
    pub language: Option<String>,
    pub domain: Option<String>,
    pub tld: Option<String>,
    /// true ise sehir/bolge alanlari sert filtre olur; degilse sadece bonus
    #[serde(default)]
    pub location_strict: bool,
    #[serde(default = "default_page")]
    pub page: usize,
    #[serde(default = "default_page_size")]
    pub page_size: usize,
    #[serde(default = "default_max_per_domain")]
    pub max_per_domain: usize,
}

fn default_page() -> usize {
    1
}
fn default_page_size() -> usize {
    10
}
fn default_max_per_domain() -> usize {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub score: f64,
    pub domain: String,
    pub site_type: Option<String>,
    pub city: Option<String>,
    pub crawl_date: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResponse {
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub took_ms: u64,
    pub results: Vec<SearchResult>,
}
