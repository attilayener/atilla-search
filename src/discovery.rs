//! Sitemap / robots.txt keşif kaynağı (Rust tarafı).
//! OSM Overpass ve Common Crawl keşfi Python API tarafındadır (api/discovery.py).

use crate::fetch::Fetcher;
use anyhow::Result;
use std::time::Duration;
use url::Url;

/// Duz metin fetch (robots.txt, sitemap.xml) — SSRF kontrollu ve pinli
/// (Fetcher::client_for) istemcilerle, boyut sinirli.
pub async fn fetch_text(
    fetcher: &Fetcher,
    url: &Url,
    max_bytes: u64,
    timeout: Duration,
) -> Result<String> {
    if url.scheme() != "http" && url.scheme() != "https" {
        anyhow::bail!("desteklenmeyen sema");
    }
    let client = fetcher
        .client_for(url)
        .await
        .map_err(|e| anyhow::anyhow!("{}", e))?;
    let resp = tokio::time::timeout(timeout, client.get(url.clone()).send())
        .await
        .map_err(|_| anyhow::anyhow!("zaman asimi: {}", url))??
        .error_for_status()?;
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::with_capacity(16 * 1024);
    use futures_util::StreamExt;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if buf.len() as u64 + chunk.len() as u64 > max_bytes {
            anyhow::bail!("robots/sitemap cok buyuk");
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
}

/// Bir sitenin robots.txt'sini getir (yoksa None).
pub async fn fetch_robots_txt(fetcher: &Fetcher, origin: &Url) -> Option<String> {
    let robots_url = origin.join("/robots.txt").ok()?;
    match fetch_text(fetcher, &robots_url, 256 * 1024, Duration::from_secs(10)).await {
        Ok(t) => Some(t),
        Err(_) => None,
    }
}

/// Sitemap XML metninden <loc> URL'lerini cikar (basit ve dayanikli tarama).
pub fn extract_locs(xml: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = xml;
    while let Some(start) = rest.find("<loc>") {
        let after = &rest[start + 5..];
        if let Some(end) = after.find("</loc>") {
            let loc = after[..end].trim();
            if !loc.is_empty() {
                out.push(loc.to_string());
            }
            rest = &after[end..];
        } else {
            break;
        }
    }
    out
}

/// Sitemap index'i ise cocuk sitemap'leri de getir (maks `max_sitemaps`).
pub async fn discover_sitemap_urls(
    fetcher: &Fetcher,
    site: &Url,
    max_urls: usize,
    max_sitemaps: usize,
    timeout: Duration,
) -> Vec<String> {
    let mut found: Vec<String> = vec![];
    let mut sitemaps: Vec<Url> = vec![];

    // 1) robots.txt icindeki Sitemap: satirlari
    if let Some(robots) = fetch_robots_txt(fetcher, site).await {
        for line in robots.lines() {
            let l = line.trim();
            if let Some(rest) = l.strip_prefix("Sitemap:").or_else(|| l.strip_prefix("sitemap:")) {
                if let Ok(u) = Url::parse(rest.trim()) {
                    sitemaps.push(u);
                }
            }
        }
    }

    // 2) yaygin sitemap konumlari
    for candidate in ["/sitemap.xml", "/sitemap_index.xml", "/sitemap-news.xml"] {
        if sitemaps.len() >= max_sitemaps + 3 {
            break;
        }
        if let Ok(u) = site.join(candidate) {
            if !sitemaps.contains(&u) {
                sitemaps.push(u);
            }
        }
    }

    let mut sitemap_count = 0;
    for sm in sitemaps {
        if found.len() >= max_urls || sitemap_count >= max_sitemaps {
            break;
        }
        // .gz sitemap'ler desteklenmez (disk tasarrufu — acip yazmayiz)
        if sm.path().ends_with(".gz") {
            continue;
        }
        sitemap_count += 1;
        if let Ok(xml) = fetch_text(fetcher, &sm, 4 * 1024 * 1024, timeout).await {
            let locs = extract_locs(&xml);
            let is_index = xml.contains("<sitemapindex");
            if is_index {
                // cocuk sitemap'leri de tara
                for l in locs {
                    if let Ok(u) = Url::parse(&l) {
                        if found.len() >= max_urls {
                            break;
                        }
                        if let Ok(child_xml) = fetch_text(fetcher, &u, 4 * 1024 * 1024, timeout).await {
                            for loc in extract_locs(&child_xml) {
                                if found.len() >= max_urls {
                                    break;
                                }
                                found.push(loc);
                            }
                        }
                    }
                }
            } else {
                for loc in locs {
                    if found.len() >= max_urls {
                        break;
                    }
                    found.push(loc);
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_locs() {
        let xml = r#"<?xml version="1.0"?>
        <urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
          <url><loc>https://example.com/a</loc></url>
          <url><loc>https://example.com/b</loc></url>
        </urlset>"#;
        let locs = extract_locs(xml);
        assert_eq!(locs.len(), 2);
        assert_eq!(locs[0], "https://example.com/a");
    }

    #[test]
    fn malformed_xml_no_panic() {
        assert!(extract_locs("<loc>abc").is_empty());
        assert!(extract_locs("").is_empty());
    }
}
