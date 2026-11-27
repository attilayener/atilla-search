//! URL normalizasyonu, dosya uzantisi filtreleme ve domain cikarimi.

use url::Url;

/// Indirilmesi yasaklanan dosya uzantilari (resim/video/ses/PDF/arsiv/binary).
pub const BLOCKED_EXTENSIONS: &[&str] = &[
    // Resim
    "jpg", "jpeg", "png", "gif", "webp", "svg", "bmp", "tif", "tiff", "avif",
    "ico", "heic", "heif",
    // Video
    "mp4", "webm", "mov", "avi", "mkv", "flv", "wmv", "m4v", "mpg", "mpeg",
    // Ses
    "mp3", "wav", "ogg", "flac", "aac", "m4a", "wma", "opus",
    // Dokuman
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp",
    "rtf",
    // Arsiv
    "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "tgz", "iso", "cab",
    // Binary / diger
    "exe", "msi", "apk", "dmg", "deb", "rpm", "bin", "dmg", "jar", "war",
    "wasm", "woff", "woff2", "ttf", "otf", "eot", "swf", "psd", "ai", "eps",
    "csv", "tsv", "xml" /* sitemap haric ayiklanir */, "json", "rss", "atom",
];

/// Takip parametreleri (tracking) - normalize edilirken atilir.
const TRACKING_PARAMS: &[&str] = &[
    "gclid", "fbclid", "msclkid", "mc_cid", "mc_eid", "dclid", "yclid",
    "igshid", "si", "spm", "scm", "_ga", "_gl", "gclsrc", "wbraid", "gbraid",
    "ref", "ref_src", "ref_url", "fb_ref", "referrer", "origin",
];

fn is_tracking_param(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("utm_") || TRACKING_PARAMS.contains(&n.as_str())
}

/// URL'yi normalize et: kucuk host, www atilir, fragment atilir,
/// tracking parametreleri atilir, kalan parametreler siralanir,
/// bos query atilir, trailing slash (kok haric) atilir.
pub fn normalize(url: &Url) -> Option<Url> {
    if url.scheme() != "http" && url.scheme() != "https" {
        return None;
    }
    let mut out = url.clone();
    out.set_fragment(None);

    // host kucuk harf + www. at
    if let Some(host) = out.host_str() {
        let mut h = host.to_ascii_lowercase();
        if h.starts_with("www.") {
            h = h[4..].to_string();
        }
        out.set_host(Some(&h)).ok()?;
    }

    // default port at
    match out.port() {
        Some(80) if out.scheme() == "http" => {
            out.set_port(None).ok()?;
        }
        Some(443) if out.scheme() == "https" => {
            out.set_port(None).ok()?;
        }
        _ => {}
    }

    // tracking parametrelerini at, kalanlari sirala
    let cleaned: Vec<(String, String)> = out
        .query_pairs()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .filter(|(k, _)| !is_tracking_param(k))
        .collect();
    if cleaned.is_empty() {
        out.set_query(None);
    } else {
        let mut sorted = cleaned.clone();
        sorted.sort();
        let q: String = sorted
            .iter()
            .map(|(k, v)| format!("{}={}", k, v))
            .collect::<Vec<_>>()
            .join("&");
        out.set_query(Some(&q));
    }

    // trailing slash at (kok yol haric)
    let path = out.path().to_string();
    if path.len() > 1 && path.ends_with('/') {
        out.set_path(&path[..path.len() - 1]);
    }

    // Yinelenen slash'lar
    let p = out.path().to_string();
    if p.contains("//") {
        let collapsed = p.replace("//", "/");
        out.set_path(&collapsed);
    }

    Some(out)
}

/// Normalize edilmis string olarak dondurur.
pub fn normalize_str(url_str: &str) -> Option<String> {
    let u = Url::parse(url_str).ok()?;
    let n = normalize(&u)?;
    Some(n.as_str().trim_end_matches('?').to_string())
}

/// URL yolu bir yasakli dosya uzantisiyla mi bitiyor?
pub fn has_blocked_extension(url: &Url) -> bool {
    let path = url.path().to_ascii_lowercase();
    let Some(dot) = path.rfind('.') else {
        return false;
    };
    let ext = &path[dot + 1..];
    if ext.is_empty() || ext.len() > 10 {
        return false;
    }
    BLOCKED_EXTENSIONS.contains(&ext)
}

/// Sitemap/robots keşfi icin ozel izin: xml/rss/atom uzantili dosyalar
/// sadece discovery baglaminda istenebilir.
pub fn is_sitemap_url(url: &Url) -> bool {
    let path = url.path().to_ascii_lowercase();
    path.contains("sitemap") || path.ends_with(".xml") || path.ends_with(".rss") || path.ends_with(".atom")
}

/// Host'tan kayitli domain (yaklasik eTLD+1) cikarir.
/// IP adresi barindiran hostlarda dogrudan host'u dondurur.
pub fn registrable_domain(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Some(host.to_string());
    }
    let host = url.domain()?;
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return Some(host.to_string());
    }
    let second_level = labels[labels.len() - 2];
    let tld = labels[labels.len() - 1];
    let multi: &[&str] = &[
        "com", "org", "net", "gov", "edu", "co", "k12", "bel", "av", "dr", "ac",
        "or", "ne", "go", "mil",
    ];
    if tld.len() == 2 && multi.contains(&second_level) && labels.len() >= 3 {
        Some(labels[labels.len() - 3..].join("."))
    } else {
        Some(labels[labels.len() - 2..].join("."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> String {
        normalize_str(s).unwrap()
    }

    #[test]
    fn normalize_basic() {
        assert_eq!(n("http://example.com"), "https://example.com/".replace("https://example.com/", "http://example.com/"));
    }

    #[test]
    fn normalize_www_and_slash() {
        assert_eq!(n("http://WWW.Example.com/"), "http://example.com/");
        assert_eq!(n("http://example.com/page/"), "http://example.com/page");
    }

    #[test]
    fn normalize_tracking() {
        assert_eq!(
            n("http://example.com/page?utm_source=x&id=2"),
            "http://example.com/page?id=2"
        );
        assert_eq!(
            n("http://example.com/p?a=2&b=1"),
            "http://example.com/p?a=2&b=1".replace("a=2&b=1", "a=2&b=1")
        );
    }

    #[test]
    fn normalize_dedupes() {
        // ayni parametre farkli sirada -> ayni normalize deger
        assert_eq!(
            n("http://example.com/p?b=1&a=2"),
            n("http://example.com/p?a=2&b=1")
        );
    }

    #[test]
    fn normalize_fragment() {
        assert_eq!(n("http://example.com/page#section"), "http://example.com/page");
    }

    #[test]
    fn blocked_extensions() {
        let u = Url::parse("https://example.com/photo.jpg").unwrap();
        assert!(has_blocked_extension(&u));
        let u = Url::parse("https://example.com/file.PDF").unwrap();
        assert!(has_blocked_extension(&u));
        let u = Url::parse("https://example.com/archive.zip?x=1").unwrap();
        assert!(has_blocked_extension(&u));
        let u = Url::parse("https://example.com/video.mp4").unwrap();
        assert!(has_blocked_extension(&u));
        let u = Url::parse("https://example.com/menu.html").unwrap();
        assert!(!has_blocked_extension(&u));
        let u = Url::parse("https://example.com/samsun-doner").unwrap();
        assert!(!has_blocked_extension(&u));
    }

    #[test]
    fn domain_extraction() {
        let u = Url::parse("https://www.omu.edu.tr/fakulte").unwrap();
        assert_eq!(registrable_domain(&u).unwrap(), "omu.edu.tr");
        let u = Url::parse("https://blog.example.com/post").unwrap();
        assert_eq!(registrable_domain(&u).unwrap(), "example.com");
        let u = Url::parse("https://example.co.uk/x").unwrap();
        assert_eq!(registrable_domain(&u).unwrap(), "example.co.uk");
    }

    #[test]
    fn rejects_non_http() {
        assert!(normalize_str("ftp://example.com/x").is_none());
        assert!(normalize_str("javascript:void(0)").is_none());
        assert!(normalize_str("mailto:a@b.com").is_none());
    }
}
