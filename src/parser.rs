//! HTML ayristirici: scraper (html5ever) uzerinden RAM'de isler.
//! script/style/noscript/svg/template/navigation boilerplate atilir;
//! title, meta description, h1, metin ve linkler cikarilir.
//! Bozuk HTML asla panic uretmez (html5ever toleranli ayristirir).

use ego_tree::NodeRef;
use scraper::{Html, Node};
use url::Url;

/// Ilk esleseni getir (lifetime, dokumandan turer).
fn select_first<'a>(doc: &'a Html, sel: &str) -> Option<scraper::ElementRef<'a>> {
    let s = scraper::Selector::parse(sel).ok()?;
    doc.select(&s).next()
}

/// Tum eslesenleri getir.
fn select_all<'a>(doc: &'a Html, sel: &str) -> Vec<scraper::ElementRef<'a>> {
    match scraper::Selector::parse(sel) {
        Ok(s) => doc.select(&s).collect(),
        Err(_) => vec![],
    }
}

const SKIP_TEXT_TAGS: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "iframe", "canvas",
    "nav", "aside", "footer", "header", "form", "select", "button",
];

const MAX_BODY_CHARS: usize = 250_000;
const MAX_LINKS: usize = 500;

/// HTML govdesini dogru charset ile cozumler.
///
/// Oncelik sirasi:
///   1. HTTP Content-Type basligindaki charset (orn. windows-1254)
///   2. HTML <meta charset=...> / http-equiv (ilk 2048 bayt taranir)
///   3. UTF-8 BOM
///   4. UTF-8 (varsayilan; gecersiz baytlar U+FFFD'ye duser)
///
/// Turkiye'deki bircok site hala windows-1254 / ISO-8859-9 gonderdiginden
/// bu adim Turkee metnin bozulmadan indekslenmesi icin kritiktir.
pub fn decode_html(body: &[u8], content_type: &str) -> String {
    // 1) Content-Type charset
    if let Some(cs) = extract_charset(content_type) {
        if let Some(enc) = encoding_rs::Encoding::for_label(cs.as_bytes()) {
            let (cow, _actual, had_errors) = enc.decode(body);
            if !had_errors {
                return cow.into_owned();
            }
        }
    }
    // 2) HTML meta charset (ilk 2048 bayt)
    let head = &body[..body.len().min(2048)];
    let head_str = String::from_utf8_lossy(head).to_ascii_lowercase();
    if let Some(cs) = head_str
        .find("charset=")
        .map(|i| {
            let rest = &head_str[i + 8..];
            let rest = rest.trim_start_matches('"').trim_start_matches('\'');
            let end = rest
                .find(|c: char| c == '"' || c == '\'' || c == '>' || c == ';' || c.is_whitespace())
                .unwrap_or(rest.len());
            rest[..end].to_string()
        })
        .filter(|s| !s.is_empty())
    {
        if let Some(enc) = encoding_rs::Encoding::for_label(cs.as_bytes()) {
            let (cow, _actual, had_errors) = enc.decode(body);
            if !had_errors {
                return cow.into_owned();
            }
        }
    }
    // 3-4) UTF-8 (BOM otomatik ele alinir)
    String::from_utf8_lossy(body).into_owned()
}

fn extract_charset(content_type: &str) -> Option<String> {
    let lower = content_type.to_ascii_lowercase();
    let idx = lower.find("charset=")?;
    let rest = &content_type[idx + 8..];
    let rest = rest.trim_start_matches('"').trim_start_matches('\'');
    let end = rest
        .find(|c: char| c == '"' || c == '\'' || c == ';' || c.is_whitespace())
        .unwrap_or(rest.len());
    let cs = rest[..end].to_string();
    if cs.is_empty() {
        None
    } else {
        Some(cs)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExtractedLink {
    pub url: String,
    pub anchor: String,
    pub nofollow: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedPage {
    pub title: String,
    pub description: String,
    pub canonical: Option<Url>,
    pub lang: Option<String>,
    pub h1: Vec<String>,
    pub h2: Vec<String>,
    /// Boilerplate azaltilmis ana metin
    pub body_text: String,
    /// <main> / <article> icindeki metin (snippet icin oncelikli)
    pub main_text: String,
    pub links: Vec<ExtractedLink>,
}

/// HTML belgesini ayristir. `base` goreli linkleri cozmek icin kullanilir.
pub fn parse_html(html: &str, base: &Url) -> ParsedPage {
    let doc = Html::parse_document(html);
    let mut page = ParsedPage::default();

    // title
    if let Some(t) = select_first(&doc, "title") {
        page.title = t.text().collect::<Vec<_>>().join("").trim().chars().take(300).collect();
    }
    if page.title.is_empty() {
        if let Some(m) = select_first(&doc, "meta[property='og:title']") {
            if let Some(c) = m.value().attr("content") {
                page.title = c.trim().chars().take(300).collect();
            }
        }
    }

    // description
    if let Some(m) = select_first(&doc, "meta[name='description']") {
        if let Some(c) = m.value().attr("content") {
            page.description = c.trim().chars().take(500).collect();
        }
    }
    if page.description.is_empty() {
        if let Some(m) = select_first(&doc, "meta[property='og:description']") {
            if let Some(c) = m.value().attr("content") {
                page.description = c.trim().chars().take(500).collect();
            }
        }
    }

    // canonical
    if let Some(c) = select_first(&doc, "link[rel='canonical']") {
        if let Some(href) = c.value().attr("href") {
            page.canonical = base.join(href).ok();
        }
    }

    // lang
    if let Some(html_el) = select_first(&doc, "html") {
        if let Some(l) = html_el.value().attr("lang") {
            page.lang = Some(l.split('-').next().unwrap_or(l).to_string());
        }
    }

    // h1 / h2
    for h in select_all(&doc, "h1").into_iter().take(5) {
        let t: String = h.text().collect::<Vec<_>>().join(" ").trim().chars().take(200).collect();
        if !t.is_empty() {
            page.h1.push(t);
        }
    }
    for h in select_all(&doc, "h2").into_iter().take(10) {
        let t: String = h.text().collect::<Vec<_>>().join(" ").trim().chars().take(200).collect();
        if !t.is_empty() {
            page.h2.push(t);
        }
    }

    // Agac yuruyusu: metin topla + linkleri cikar
    let root = doc.tree.root();
    let mut body = String::new();
    let mut main = String::new();
    walk(
        root,
        base,
        &mut page,
        &mut body,
        &mut main,
        false,
        false,
    );
    page.body_text = body.trim().to_string();
    page.main_text = main.trim().to_string();
    if page.main_text.is_empty() {
        page.main_text = page.body_text.clone();
    }
    page
}

#[allow(clippy::too_many_arguments)]
fn walk(
    node: NodeRef<Node>,
    base: &Url,
    page: &mut ParsedPage,
    body: &mut String,
    main: &mut String,
    skip: bool,
    in_main: bool,
) {
    for child in node.children() {
        match child.value() {
            Node::Text(t) => {
                if skip {
                    continue;
                }
                let txt = t.trim();
                if txt.is_empty() {
                    continue;
                }
                if body.len() < MAX_BODY_CHARS {
                    body.push_str(txt);
                    body.push(' ');
                }
                if in_main && main.len() < MAX_BODY_CHARS {
                    main.push_str(txt);
                    main.push(' ');
                }
            }
            Node::Element(el) => {
                let tag = el.name();
                let child_skip = skip || SKIP_TEXT_TAGS.contains(&tag);
                let child_main = in_main || tag == "main" || tag == "article";
                if tag == "a" {
                    if let Some(href) = el.attr("href") {
                        if page.links.len() < MAX_LINKS {
                            let nofollow = el
                                .attr("rel")
                                .map(|r| r.to_ascii_lowercase().contains("nofollow"))
                                .unwrap_or(false);
                            let href_trim = href.trim();
                            let skip_scheme = href_trim.starts_with("javascript:")
                                || href_trim.starts_with("mailto:")
                                || href_trim.starts_with("tel:")
                                || href_trim.starts_with("data:")
                                || href_trim.starts_with('#');
                            if !skip_scheme && !href_trim.is_empty() {
                                if let Ok(abs) = base.join(href_trim) {
                                    if abs.scheme() == "http" || abs.scheme() == "https" {
                                        let anchor: String = scraper::ElementRef::wrap(child)
                                            .map(|e| {
                                                e.text().collect::<Vec<_>>().join(" ")
                                            })
                                            .unwrap_or_default()
                                            .trim()
                                            .chars()
                                            .take(120)
                                            .collect();
                                        page.links.push(ExtractedLink {
                                            url: abs.to_string(),
                                            anchor,
                                            nofollow,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                walk(child, base, page, body, main, child_skip, child_main);
            }
            Node::Document | Node::Fragment => {
                walk(child, base, page, body, main, skip, in_main);
            }
            _ => {}
        }
    }
}

/// Strateji terimlerine gore 300-500 karakterlik snippet uret.
/// Body kalici saklanmaz; snippet crawl aninda uretilir.
pub fn build_snippet(parsed: &ParsedPage, terms: &[String], max_chars: usize) -> String {
    let max_chars = max_chars.clamp(200, 600);
    let text = if !parsed.main_text.is_empty() {
        &parsed.main_text
    } else {
        &parsed.body_text
    };
    if text.is_empty() {
        return parsed.description.clone();
    }

    let folded_terms: Vec<String> = terms.iter().map(|t| crate::textnorm::fold(t)).collect();

    // Terim gecen ilk cumleyi/cumle grubunu bul
    let sentences: Vec<&str> = split_sentences(text);
    let mut best_window: Option<String> = None;
    let mut best_score = 0usize;
    let windows = sentences.len();
    for start in 0..windows {
        let mut chunk = String::new();
        for s in sentences.iter().skip(start) {
            if chunk.chars().count() + s.chars().count() > max_chars {
                break;
            }
            chunk.push_str(s);
            chunk.push(' ');
        }
        if chunk.is_empty() {
            continue;
        }
        let folded = crate::textnorm::fold(&chunk);
        let score = folded_terms
            .iter()
            .filter(|t| !t.is_empty() && folded.contains(t.as_str()))
            .count();
        if score > best_score {
            best_score = score;
            best_window = Some(chunk.clone());
        }
        if best_score == folded_terms.len() {
            break;
        }
    }

    let result = best_window.unwrap_or_else(|| {
        text.chars().take(max_chars).collect::<String>()
    });
    result.trim().chars().take(max_chars).collect()
}

fn split_sentences(text: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut start = 0usize;
    for (i, c) in text.char_indices() {
        if c == '.' || c == '!' || c == '?' || c == '\n' {
            let piece = &text[start..i + c.len_utf8()];
            if !piece.trim().is_empty() {
                out.push(piece.trim());
            }
            start = i + c.len_utf8();
        }
    }
    if start < text.len() {
        let piece = &text[start..];
        if !piece.trim().is_empty() {
            out.push(piece.trim());
        }
    }
    if out.is_empty() {
        out.push(text);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_page() {
        let base = Url::parse("https://example.com/samsun/doner").unwrap();
        let html = r#"
        <html lang="tr">
        <head>
            <title>Samsun Döner Rehberi</title>
            <meta name="description" content="Samsun'da en iyi dönerciler">
            <link rel="canonical" href="https://example.com/samsun/doner">
        </head>
        <body>
            <nav><a href="/gizli-nav">Gezinme</a> menü tekrarı menü tekrarı</nav>
            <main>
            <h1>Samsun'da Döner</h1>
            <p>Samsun'da döner yenecek en iyi yerler. Atakum sahilinde dönerciler.</p>
            <a href="/atakum">Atakum Restoranları</a>
            <a href="https://diger-site.com/doner">Diğer Site</a>
            <img src="/foto.jpg" alt="döner">
            <a href="/menu.pdf">Menü PDF</a>
            <a href="/arsiv.zip" rel="nofollow">Arşiv</a>
            </main>
            <script>var x = "burası gelmemeli";</script>
            <footer>tüm hakları saklıdır tekrar tekrar</footer>
        </body>
        </html>
        "#;
        let p = parse_html(html, &base);
        assert_eq!(p.title, "Samsun Döner Rehberi");
        assert_eq!(p.description, "Samsun'da en iyi dönerciler");
        assert_eq!(p.lang.as_deref(), Some("tr"));
        assert!(p.h1[0].contains("Samsun"));
        // script ve nav metni gelmemeli
        assert!(!p.body_text.contains("gelmemeli"));
        assert!(!p.body_text.contains("menü tekrarı"));
        assert!(p.body_text.contains("Atakum sahilinde"));
        // linkler: img href'i <a> olmadigi icin link sayisina girmez
        assert_eq!(p.links.len(), 5);
        assert!(p.links.iter().any(|l| l.url == "https://example.com/gizli-nav"));
        assert!(p.links.iter().any(|l| l.url == "https://example.com/atakum"));
        assert!(p.links.iter().any(|l| l.url == "https://diger-site.com/doner"));
        assert!(p.links.iter().any(|l| l.url.ends_with(".pdf")));
        assert!(p.links.iter().any(|l| l.url.ends_with(".zip") && l.nofollow));
    }

    #[test]
    fn broken_html_no_panic() {
        let base = Url::parse("https://example.com/").unwrap();
        let p = parse_html("<html><body><p>bozuk <b>html", &base);
        assert!(p.body_text.contains("bozuk"));
        let p = parse_html("", &base);
        assert_eq!(p.body_text, "");
        let p = parse_html("\u{0}\u{1}<script>", &base);
        assert!(p.links.is_empty());
    }

    #[test]
    fn snippet_prefers_term_matches() {
        let base = Url::parse("https://example.com/").unwrap();
        let html = r#"
        <html><body><main>
        <p>Giriş sayfası hoş geldiniz.</p>
        <p>Samsun'da döner satan mekânlar listesi burada.</p>
        </main></body></html>"#;
        let p = parse_html(html, &base);
        let s = build_snippet(&p, &["döner".into(), "samsun".into()], 300);
        assert!(s.contains("döner"));
    }

    #[test]
    fn decode_html_utf8_header() {
        let body = "<html><body>Samsun'da d\u{f6}ner</body></html>".as_bytes();
        let out = decode_html(body, "text/html; charset=utf-8");
        assert!(out.contains("d\u{f6}ner"), "utf-8 dogru cozulmeli: {out}");
    }

    #[test]
    fn decode_html_windows1254_header() {
        // "Samsun'da döner" windows-1254 kodlu baytlar (ö = 0xF6)
        let body: Vec<u8> = b"<html><body>Samsun'da d".to_vec();
        let body = [body, vec![0xF6], b"ner</body></html>".to_vec()].concat();
        let out = decode_html(&body, "text/html; charset=windows-1254");
        assert!(out.contains("d\u{f6}ner"), "windows-1254 cozulmeli: {out}");
    }

    #[test]
    fn decode_html_meta_charset_fallback() {
        // Content-Type'da charset yok; HTML meta icinde windows-1254
        let body: Vec<u8> = b"<html><head><meta charset=\"windows-1254\"></head><body>d".to_vec();
        let body = [body, vec![0xF6], b"ner</body></html>".to_vec()].concat();
        let out = decode_html(&body, "text/html");
        assert!(out.contains("d\u{f6}ner"), "meta charset kullanilmali: {out}");
    }

    #[test]
    fn decode_html_defaults_utf8() {
        let body = "<html><body>t\u{fc}rk\u{e7}e</body></html>".as_bytes();
        let out = decode_html(body, "text/html");
        assert!(out.contains("t\u{fc}rk\u{e7}e"));
    }
}
