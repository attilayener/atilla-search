//! Relevance Engine: sayfanin crawl stratejisiyle ilgisini puanlar (§37)
//! ve frontier onceligini hesaplar (§26).

use crate::classifier;
use crate::models::Strategy;
use crate::parser::ParsedPage;
use crate::textnorm::{fold, token_set};
use std::collections::HashSet;

/// Sayfa puanlama agirliklari (spec §37)
pub struct Weights {
    pub title_match: f64,
    pub h1_match: f64,
    pub url_match: f64,
    pub description_match: f64,
    pub body_match: f64,
    pub location_match: f64,
    pub site_type_match: f64,
    pub domain_match: f64,
    pub freshness: f64,
}

impl Default for Weights {
    fn default() -> Self {
        Self {
            title_match: 10.0,
            h1_match: 8.0,
            url_match: 6.0,
            description_match: 5.0,
            body_match: 3.0,
            location_match: 8.0,
            site_type_match: 6.0,
            domain_match: 4.0,
            freshness: 2.0,
        }
    }
}

fn any_term_in(hay_tokens: &HashSet<String>, terms: &[String]) -> usize {
    terms.iter().filter(|t| hay_tokens.contains(&fold(t))).count()
}

fn contains_ci(hay: &str, terms: &[String]) -> usize {
    let h = fold(hay);
    terms.iter().filter(|t| !t.is_empty() && h.contains(&fold(t))).count()
}

/// Sayfanin stratejiye gore relevance puani.
pub fn score_page(
    strategy: &Strategy,
    parsed: &ParsedPage,
    url: &str,
    domain: &str,
    site_type: &str,
) -> f64 {
    let w = Weights::default();
    let terms: Vec<String> = strategy
        .target_terms
        .iter()
        .filter(|t| !t.is_empty())
        .cloned()
        .collect();
    let loc_terms: Vec<String> = strategy
        .location_terms
        .iter()
        .filter(|t| !t.is_empty())
        .cloned()
        .collect();
    if terms.is_empty() && loc_terms.is_empty() {
        return w.body_match; // strateji yoksa nötr puan
    }

    let mut score = 0.0;

    // Title match
    let title_tokens = token_set(&parsed.title);
    score += w.title_match * any_term_in(&title_tokens, &terms) as f64 / terms.len().max(1) as f64;

    // H1 match
    let h1_text = parsed.h1.join(" ");
    let h1_tokens = token_set(&h1_text);
    score += w.h1_match * any_term_in(&h1_tokens, &terms) as f64 / terms.len().max(1) as f64;

    // URL match
    score += w.url_match * contains_ci(url, &terms) as f64 / terms.len().max(1) as f64;

    // Description match
    let desc_tokens = token_set(&parsed.description);
    score += w.description_match * any_term_in(&desc_tokens, &terms) as f64
        / terms.len().max(1) as f64;

    // Main body match (token frekansina degil, eslesen terim sayisina bakilir)
    let body_sample: String = parsed.body_text.chars().take(20_000).collect();
    let body_tokens = token_set(&body_sample);
    score += w.body_match * any_term_in(&body_tokens, &terms) as f64 / terms.len().max(1) as f64;

    // Location match (yerel aramalarda en gcl sinyallerden)
    if !loc_terms.is_empty() {
        let mut loc_hits = 0usize;
        loc_hits += contains_ci(&parsed.title, &loc_terms);
        loc_hits += contains_ci(&h1_text, &loc_terms);
        loc_hits += contains_ci(url, &loc_terms);
        loc_hits += contains_ci(&parsed.description, &loc_terms);
        loc_hits += contains_ci(&body_sample, &loc_terms).min(3);
        score += w.location_match * (loc_hits.min(5) as f64) / 5.0;
    }

    // Site type match
    if !strategy.preferred_site_types.is_empty() {
        if strategy
            .preferred_site_types
            .iter()
            .any(|t| fold(t) == fold(site_type))
        {
            score += w.site_type_match;
        }
    }

    // Domain/topic match
    score += w.domain_match * contains_ci(domain, &terms) as f64 / terms.len().max(1) as f64;

    score
}

/// Frontier oncelik puani: crawler'in hangi URL'yi once ziyaret edecegine karar verir.
/// Sinyaller: sorgu iliskisi, konum iliskisi, site turu, domain, baglam, derinlik.
pub fn compute_priority(
    strategy: &Strategy,
    url: &str,
    domain: &str,
    depth: usize,
    source: &str,
    geo: Option<(f64, f64)>,
    anchor: &str,
) -> f64 {
    let mut p = 10.0;
    let terms = &strategy.target_terms;
    let loc_terms = &strategy.location_terms;

    // URL/domain terim eslesmesi
    p += 8.0 * contains_ci(url, terms) as f64;
    p += 4.0 * contains_ci(domain, terms) as f64;

    // Konum sinyali
    if !loc_terms.is_empty() {
        p += 8.0 * contains_ci(url, loc_terms) as f64 / loc_terms.len().max(1) as f64;
        p += 6.0 * contains_ci(domain, loc_terms) as f64 / loc_terms.len().max(1) as f64;
        p += 2.0 * contains_ci(anchor, loc_terms) as f64 / loc_terms.len().max(1) as f64;
    }

    // Baglam (anchor text) terim eslesmesi
    p += 3.0 * contains_ci(anchor, terms) as f64 / terms.len().max(1) as f64;

    // Kaynak bonusu: OSM koordinatli isletme cekirdekleri cok degerli
    if source == "osm" {
        p += 15.0;
    }
    if source == "sitemap" {
        p += 5.0;
    }
    if source == "commoncrawl" {
        p += 3.0;
    }
    if geo.is_some() {
        p += 8.0;
    }

    // Site turu domain ipuclari
    for (ty, bonus) in domain_type_hints(domain) {
        if strategy.preferred_site_types.iter().any(|s| fold(s) == fold(ty)) {
            p += bonus;
        }
    }

    // Derinlik cezasi
    p -= (depth as f64) * 2.0;

    p.clamp(0.0, 100.0)
}

fn domain_type_hints(domain: &str) -> Vec<(&'static str, f64)> {
    let d = fold(domain);
    let mut v = vec![];
    if d.ends_with(".edu.tr") || d.ends_with(".edu") {
        v.push(("education", 3.0));
    }
    if d.contains(".gov") || d.ends_with(".bel.tr") {
        v.push(("government", 3.0));
    }
    if d.contains("forum") {
        v.push(("forum", 2.0));
    }
    if d.contains("blog") {
        v.push(("blog", 2.0));
    }
    v
}

/// Stratejideki site turu ipuclarna göre domain uygun mu (TLD filtresi).
pub fn tld_allowed(strategy: &Strategy, domain: &str) -> bool {
    if strategy.tld_filter.is_empty() {
        return true;
    }
    strategy
        .tld_filter
        .iter()
        .any(|t| domain.to_ascii_lowercase().ends_with(&t.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_html;
    use url::Url;

    fn samsun_strategy() -> Strategy {
        Strategy {
            target_terms: vec!["döner".into(), "restoran".into(), "kebap".into(), "ızgara".into()],
            location_terms: vec!["samsun".into(), "atakum".into()],
            preferred_site_types: vec!["business".into(), "restaurant".into()],
            scope: Some("LOCAL".into()),
            ..Default::default()
        }
    }

    #[test]
    fn samsun_doner_page_scores_high() {
        let base = Url::parse("https://ornek.com/samsun/doner").unwrap();
        let html = r#"<html><head><title>Samsun Döner Rehberi</title></head><body><main>
        <h1>Samsun'da Döner</h1><p>Samsun Atakum'da döner restoranı. Kebap ve ızgara çeşitleri.</p>
        </main></body></html>"#;
        let parsed = parse_html(html, &base);
        let s = score_page(&samsun_strategy(), &parsed, "https://ornek.com/samsun/doner", "ornek.com", "restaurant");
        assert!(s > 20.0, "puan yuksek olmali, alindi: {}", s);
    }

    #[test]
    fn unrelated_page_scores_low() {
        let base = Url::parse("https://site.com/iphone-degisimi").unwrap();
        let html = r#"<html><head><title>iPhone Değişimi</title></head><body><main>
        <p>Telefon değişimi ve garanti koşulları hakkında bilgiler.</p></main></body></html>"#;
        let parsed = parse_html(html, &base);
        let s = score_page(&samsun_strategy(), &parsed, "https://site.com/iphone", "site.com", "unknown");
        assert!(s < 10.0, "puan dusuk olmali, alindi: {}", s);
    }

    #[test]
    fn priority_prefers_samsun_doner() {
        let st = samsun_strategy();
        let high = compute_priority(&st, "https://samsun-doner.com/doner", "samsun-doner.com", 1, "link", None, "Samsun döner restoranı");
        let low = compute_priority(&st, "https://randomsite.org/iphone", "randomsite.org", 3, "link", None, "iPhone");
        assert!(high > low, "high={} low={}", high, low);
        let osm = compute_priority(&st, "https://isletme.com/", "isletme.com", 0, "osm", Some((41.3, 36.3)), "İşletme");
        assert!(osm > high);
    }

    #[test]
    fn tld_filter() {
        let mut st = samsun_strategy();
        assert!(tld_allowed(&st, "example.com"));
        st.tld_filter = vec![".tr".into(), ".com.tr".into()];
        assert!(tld_allowed(&st, "omu.edu.tr"));
        assert!(tld_allowed(&st, "example.com.tr"));
        assert!(!tld_allowed(&st, "example.com"));
    }
}
