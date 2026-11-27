//! HTTP fetcher: content-type on-kontrolu, content-length kontrolu,
//! akis uzerinden boyut siniri, manuel redirect takibi (her adimda SSRF
//! kontrolu) ve per-domain IP-pinlenmis istemci havuzu.
//!
//! Onemli: HTML disindaki icerigin BODY'si ASLA indirilmez.
//! reqwest'te `send()` dondugunde yalnizca header'lar alinmistir;
//! body yalnizca `bytes_stream()` tuketildiginde indirilir.
//! Reddedilen yanitlarda body hic tuketilmez (baglanti iptal edilir).
//!
//! SSRF: her domain icin DNS cozumlemesi yapilir, private IP'ler reddedilir
//! ve baglanti dogrulanmis IP'ye sabitlenir (ClientBuilder::resolve).
//! Bu ayni zamanda domain basina baglanti havuzu saglar.

use crate::ssrf;
use anyhow::Result;
use dashmap::DashMap;
use futures_util::StreamExt;
use std::time::Duration;
use url::Url;

const MAX_PINNED_DOMAINS: usize = 4096;

#[derive(Debug, Clone)]
pub struct FetchOptions {
    pub max_bytes: u64,
    pub max_redirects: u32,
    pub timeout: Duration,
    pub user_agent: String,
    /// SADECE TEST: 127.0.0.1 gibi private adreslere izin ver (SSRF korumasini devre disi birakir)
    pub allow_private_hosts: bool,
}

impl Default for FetchOptions {
    fn default() -> Self {
        Self {
            max_bytes: 2 * 1024 * 1024,
            max_redirects: 5,
            timeout: Duration::from_secs(15),
            user_agent: "AtillaSearch/0.1".into(),
            allow_private_hosts: false,
        }
    }
}

#[derive(Debug)]
pub enum FetchOutcome {
    /// Kabul edilen HTML yaniti (body RAM'de, islenince atilir)
    Html {
        final_url: Url,
        status: u16,
        content_type: String,
        body: Vec<u8>,
        body_bytes_read: u64,
        redirects: u32,
    },
    /// Istek yapildi ama body indirilmeden reddedildi
    Rejected {
        final_url: Url,
        status: Option<u16>,
        content_type: Option<String>,
        reason: String,
        redirects: u32,
    },
    /// Ag hatasi / HTTP hatasi (retry olabilir)
    Failed {
        final_url: Url,
        status: Option<u16>,
        reason: String,
        retryable: bool,
        redirects: u32,
    },
}

/// Per-domain istemci havuzu: her domain dogrulanmis IP'ye pinlenir.
pub struct Fetcher {
    opts: FetchOptions,
    clients: DashMap<String, reqwest::Client>,
}

impl Fetcher {
    pub fn new(opts: FetchOptions) -> Self {
        Self {
            opts,
            clients: DashMap::new(),
        }
    }

    /// Bir host icin (SSRF dogrulamali, IP-pinli) istemci dondurur.
    pub async fn client_for(&self, url: &Url) -> Result<reqwest::Client, String> {
        let host = url.host_str().ok_or("host yok")?.to_string();
        if let Some(c) = self.clients.get(&host) {
            return Ok(c.clone());
        }
        let port = url.port_or_known_default().unwrap_or(80);
        // SSRF: DNS coz + private IP kontrolu (test modunda atlanabilir)
        let pinned = if self.opts.allow_private_hosts {
            match ssrf::resolve_validated(&host, port).await {
                Ok(a) => a,
                Err(_) => std::net::SocketAddr::new(
                    std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)),
                    port,
                ),
            }
        } else {
            ssrf::resolve_validated(&host, port).await?
        };
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(self.opts.timeout)
            .connect_timeout(Duration::from_secs(10))
            .user_agent(&self.opts.user_agent)
            .resolve(&host, pinned)
            .build()
            .map_err(|e| format!("istemci olusturulamadi: {e}"))?;
        if self.clients.len() >= MAX_PINNED_DOMAINS {
            // Havuz dolu: istemci bu cagri icin kullanilir ama cache'lenmez
            return Ok(client);
        }
        self.clients.insert(host, client.clone());
        Ok(client)
    }

    /// Tek bir URL'yi fetch et. Redirect'ler manuel takip edilir; her adimda
    /// sema, SSRF ve (son adimda) content-type kontrol edilir.
    pub async fn fetch_html(&self, start_url: &Url) -> FetchOutcome {
        let mut current = start_url.clone();
        let mut redirects = 0u32;

        loop {
            // 1) Sema kontrolu
            if current.scheme() != "http" && current.scheme() != "https" {
                let reason = format!("desteklenmeyen sema: {}", current.scheme());
                return FetchOutcome::Rejected {
                    final_url: current,
                    status: None,
                    content_type: None,
                    reason,
                    redirects,
                };
            }

            // 2) SSRF kontrolu + domain-pinli istemci
            let client = match self.client_for(&current).await {
                Ok(c) => c,
                Err(reason) => {
                    return FetchOutcome::Rejected {
                        final_url: current,
                        status: None,
                        content_type: None,
                        reason: format!("SSRF engellendi: {reason}"),
                        redirects,
                    }
                }
            };

            // 3) Istek gonder (yalnizca header'lar alinir)
            let resp = match client
                .get(current.clone())
                .header("accept", "text/html,application/xhtml+xml")
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    return FetchOutcome::Failed {
                        final_url: current,
                        status: None,
                        reason: format!("ag hatasi: {e}"),
                        retryable: !e.is_builder(),
                        redirects,
                    }
                }
            };

            let status = resp.status().as_u16();

            // 4) Redirect takibi (her adimda bastan kontrol)
            if [301, 302, 303, 307, 308].contains(&status) {
                if redirects >= self.opts.max_redirects {
                    return FetchOutcome::Rejected {
                        final_url: current,
                        status: Some(status),
                        content_type: None,
                        reason: format!("cok fazla redirect (> {})", self.opts.max_redirects),
                        redirects,
                    };
                }
                let loc = resp
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string());
                match loc.and_then(|l| current.join(&l).ok()) {
                    Some(next) => {
                        redirects += 1;
                        current = next;
                        continue;
                    }
                    None => {
                        return FetchOutcome::Failed {
                            final_url: current,
                            status: Some(status),
                            reason: "redirect location eksik/gecersiz".into(),
                            retryable: false,
                            redirects,
                        }
                    }
                }
            }

            // 5) HTTP hatasi
            if !(200..300).contains(&status) {
                return FetchOutcome::Failed {
                    final_url: current,
                    status: Some(status),
                    reason: format!("http {status}"),
                    retryable: status >= 500 || status == 429,
                    redirects,
                };
            }

            // 6) Content-Type kontrolu — BODY ALINMADAN ONCE
            let ct = resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            if !content_type_allowed(&ct) {
                return FetchOutcome::Rejected {
                    final_url: current,
                    status: Some(status),
                    content_type: Some(ct.clone()),
                    reason: format!("desteklenmeyen icerik tipi: {ct}"),
                    redirects,
                };
            }

            // 7) Content-Length kontrolu — BODY ALINMADAN ONCE
            if let Some(len) = resp.content_length() {
                if len > self.opts.max_bytes {
                    return FetchOutcome::Rejected {
                        final_url: current,
                        status: Some(status),
                        content_type: Some(ct),
                        reason: format!(
                            "yanit cok buyuk: {len} bayt > limit {} bayt",
                            self.opts.max_bytes
                        ),
                        redirects,
                    };
                }
            }

            // 8) Body'yi akis uzerinden topla, siniri asarsa iptal et
            let mut stream = resp.bytes_stream();
            let mut body: Vec<u8> = Vec::with_capacity(64 * 1024);
            let mut exceeded = false;
            while let Some(chunk) = stream.next().await {
                let chunk = match chunk {
                    Ok(c) => c,
                    Err(e) => {
                        return FetchOutcome::Failed {
                            final_url: current,
                            status: Some(status),
                            reason: format!("akis hatasi: {e}"),
                            retryable: true,
                            redirects,
                        }
                    }
                };
                if body.len() as u64 + chunk.len() as u64 > self.opts.max_bytes {
                    exceeded = true;
                    break; // stream drop -> baglanti abort
                }
                body.extend_from_slice(&chunk);
            }
            if exceeded {
                return FetchOutcome::Rejected {
                    final_url: current,
                    status: Some(status),
                    content_type: Some(ct),
                    reason: format!(
                        "yanit cok buyuk: akis siniri {} bayt asildi",
                        self.opts.max_bytes
                    ),
                    redirects,
                };
            }

            let body_bytes_read = body.len() as u64;
            return FetchOutcome::Html {
                final_url: current,
                status,
                content_type: ct,
                body,
                body_bytes_read,
                redirects,
            };
        }
    }
}

fn content_type_allowed(ct: &str) -> bool {
    let mime = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    matches!(mime.as_str(), "text/html" | "application/xhtml+xml")
}

/// Genel kullanilan (pinsiz) istemci: robots.txt/sitemap fetch'i gibi
/// yardimci isler icin. SSRF kontrolu cagiran tarafda yapilir.
pub fn build_plain_client(opts: &FetchOptions) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(opts.timeout)
        .connect_timeout(Duration::from_secs(10))
        .user_agent(&opts.user_agent)
        .build()?)
}
