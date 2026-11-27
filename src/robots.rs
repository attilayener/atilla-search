//! robots.txt ayristirici ve onbellek.
//! Kendi minimal ayristiricimiz: User-agent, Disallow, Allow, Sitemap, Crawl-delay.

use std::collections::HashMap;
use url::Url;

pub const USER_AGENT_TOKEN: &str = "atillasearch";

#[derive(Debug, Clone, Default)]
pub struct RobotsRule {
    pub prefix: String,
    pub allow: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Robots {
    /// Bizi ilgilendiren kurallar (en uzun eslesen kazanir; esitlikte Allow kazanir)
    pub rules: Vec<RobotsRule>,
    pub sitemaps: Vec<String>,
    pub crawl_delay_ms: Option<u64>,
    pub fetched_at: Option<std::time::Instant>,
}

impl Robots {
    /// Hic robots.txt yoksa: her sey serbest.
    pub fn allow_all() -> Self {
        Robots::default()
    }

    pub fn is_allowed(&self, url: &Url) -> bool {
        let path_query = match url.query() {
            Some(q) => format!("{}?{}", url.path(), q),
            None => url.path().to_string(),
        };
        let mut best_len: i64 = -1;
        let mut best_allow = true;
        for r in &self.rules {
            if path_query.starts_with(&r.prefix) {
                let len = r.prefix.len() as i64;
                if len > best_len || (len == best_len && r.allow) {
                    best_len = len;
                    best_allow = r.allow;
                }
            }
        }
        if best_len < 0 {
            return true;
        }
        best_allow
    }
}

/// robots.txt metnini ayristir. Yalnizca bizi ilgilendiren agent gruplari
/// ("*" ve bizim token'imiz) dikkate alinir.
pub fn parse(text: &str, our_agent: &str) -> Robots {
    let mut robots = Robots::default();
    let mut current_agents: Vec<String> = vec![];
    // (agent, rules) gruplarini sonra eslestirmek icin topla
    let mut groups: HashMap<String, Vec<RobotsRule>> = HashMap::new();
    let mut crawl_delays: HashMap<String, u64> = HashMap::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key_raw, val_raw)) = line.split_once(':') else {
            continue;
        };
        let key = key_raw.trim().to_ascii_lowercase();
        let val = val_raw.trim().to_string();
        match key.as_str() {
            "user-agent" => {
                if !current_agents.is_empty() && !val.is_empty() {
                    // yeni grup basliyor; bir onceki grubu kapat
                }
                let agent = val.to_ascii_lowercase();
                current_agents.push(agent);
            }
            "disallow" => {
                // Bos Disallow = her sey serbest (kural olusturma)
                if !val.is_empty() {
                    for a in &current_agents {
                        groups
                            .entry(a.clone())
                            .or_default()
                            .push(RobotsRule { prefix: val.clone(), allow: false });
                    }
                }
            }
            "allow" => {
                for a in &current_agents {
                    groups
                        .entry(a.clone())
                        .or_default()
                        .push(RobotsRule { prefix: val.clone(), allow: true });
                }
            }
            "sitemap" => {
                if !val.is_empty() {
                    robots.sitemaps.push(val.clone());
                }
            }
            "crawl-delay" => {
                if let Ok(secs) = val.parse::<f64>() {
                    for a in &current_agents {
                        crawl_delays.insert(a.clone(), (secs * 1000.0) as u64);
                    }
                }
            }
            _ => {}
        }
    }

    // Ozellikle bize ait kurallar varsa onu, yoksa * kurallarini kullan
    let our = our_agent.to_ascii_lowercase();
    if let Some(rules) = groups.get(&our) {
        robots.rules = rules.clone();
    } else if let Some(rules) = groups.get("*") {
        robots.rules = rules.clone();
    }
    if let Some(d) = crawl_delays.get(&our) {
        robots.crawl_delay_ms = Some(*d);
    } else if let Some(d) = crawl_delays.get("*") {
        robots.crawl_delay_ms = Some(*d);
    }
    robots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_rules() {
        let r = parse(
            "User-agent: *\nDisallow: /private\nDisallow: /admin/\nAllow: /admin/public\nSitemap: https://example.com/sitemap.xml\nCrawl-delay: 2",
            USER_AGENT_TOKEN,
        );
        let u = Url::parse("https://example.com/private/x").unwrap();
        assert!(!r.is_allowed(&u));
        let u = Url::parse("https://example.com/admin/panel").unwrap();
        assert!(!r.is_allowed(&u));
        let u = Url::parse("https://example.com/admin/public/x").unwrap();
        assert!(r.is_allowed(&u)); // daha uzun Allow eslesmesi
        let u = Url::parse("https://example.com/page").unwrap();
        assert!(r.is_allowed(&u));
        assert_eq!(r.sitemaps, vec!["https://example.com/sitemap.xml"]);
        assert_eq!(r.crawl_delay_ms, Some(2000));
    }

    #[test]
    fn agent_specific_preferred() {
        let r = parse(
            "User-agent: *\nDisallow: /\nUser-agent: atillasearch\nDisallow: /secret",
            USER_AGENT_TOKEN,
        );
        let u = Url::parse("https://example.com/other").unwrap();
        assert!(r.is_allowed(&u));
        let u = Url::parse("https://example.com/secret/x").unwrap();
        assert!(!r.is_allowed(&u));
    }

    #[test]
    fn empty_disallow_means_allow_all() {
        let r = parse("User-agent: *\nDisallow:\n", USER_AGENT_TOKEN);
        let u = Url::parse("https://example.com/anything").unwrap();
        assert!(r.is_allowed(&u));
    }
}
