//! Site turu siniflandirici (kural tabanli heuristic).
//! Moduler yapi: ileride MLSiteClassifier ile degistirilebilir.

use crate::parser::ParsedPage;
use crate::textnorm::fold;
use std::collections::HashMap;

pub const SITE_TYPES: &[&str] = &[
    "business", "personal", "portfolio", "blog", "news", "documentation",
    "education", "government", "nonprofit", "forum", "community", "ecommerce",
    "hotel", "restaurant", "unknown",
];

fn signals() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        ("restaurant", vec![
            "restoran", "restaurant", "döner", "doner", "kebap", "kebab", "ızgara",
            "menu", "menü", "yemek", "food", "lokanta", "kebapçı", "dönerci",
            "rezervasyon", "reservation", "sipariş", "siparis",
        ]),
        ("hotel", vec![
            "otel", "hotel", "konaklama", "pansiyon", "pension", "oda", "reservation",
            "check in", "suit",
        ]),
        ("business", vec![
            "işletme", "isletme", "firma", "şirket", "sirket", "hizmet", "service",
            "contact", "iletişim", "iletisim", "telefon", "adres", "fiyat", "price",
            "company", "randevu", "teklif",
        ]),
        ("ecommerce", vec![
            "sepet", "cart", "satın al", "satin al", "add to cart", "ödeme", "odeme",
            "kargo", "teslimat", "indirim", "shop", "mağaza", "magaza", "ürünler",
        ]),
        ("news", vec![
            "haber", "news", "gazete", "son dakika", "manşet", "manset", "yazar",
            "köşe yazısı", "kose yazisi",
        ]),
        ("personal", vec![
            "hakkımda", "hakkimda", "about me", "kişisel", "kisisel", "benim",
            "my work", "hoşgeldiniz sayfama", "web günlüğüm", "my page",
        ]),
        ("portfolio", vec![
            "portföy", "portfoy", "portfolio", "çalışmalarım", "calismalarim",
            "projelerim", "galeri", "gallery", "my projects",
        ]),
        ("blog", vec![
            "blog", "günlük", "gunluk", "yazılar", "yazilar", "arşiv", "arsiv",
            "kategori", "etiket", "tag", "kaydedildi",
        ]),
        ("documentation", vec![
            "dokümantasyon", "dokumantasyon", "documentation", "docs", "api",
            "referans", "reference", "tutorial", "öğretici", "ogretici", "guide",
            "kılavuz", "kilavuz", "example", "örnek",
        ]),
        ("education", vec![
            "üniversite", "universite", "fakülte", "fakulte", "öğrenci", "ogrenci",
            "ders", "akademik", "academic", "eğitim", "egitim", "lecture",
            "department", "bölüm", "bolum", "ödev", "odev",
        ]),
        ("government", vec![
            "bakanlık", "bakanlik", "valilik", "belediye", "kamu", "resmi",
            "government", "devlet", "kurum", "t.c.",
        ]),
        ("nonprofit", vec![
            "dernek", "vakıf", "vakif", "ngo", "bağış", "bagis", "gonüllü",
            "gonullu", "nonprofit", "sivil toplum",
        ]),
        ("forum", vec![
            "forum", "konu", "thread", "reply", "cevap", "üye", "uye", "mesaj",
            "topic", "kayıt ol", "kayit ol",
        ]),
    ]
}

/// Domain bazli ipuclari
fn domain_hints(domain: &str) -> Vec<(&'static str, f64)> {
    let d = fold(domain);
    let mut hints = vec![];
    if d.ends_with(".edu.tr") || d.ends_with(".edu") {
        hints.push(("education", 3.0));
    }
    if d.contains(".gov") {
        hints.push(("government", 3.0));
    }
    if d.ends_with(".k12.tr") {
        hints.push(("education", 3.0));
    }
    if d.ends_with(".bel.tr") {
        hints.push(("government", 3.0));
    }
    if d.ends_with(".org") || d.ends_with(".org.tr") {
        hints.push(("nonprofit", 1.0));
    }
    if d.contains("forum") {
        hints.push(("forum", 2.0));
    }
    if d.contains("news") || d.contains("haber") || d.contains("gazete") {
        hints.push(("news", 2.0));
    }
    if d.contains("blog") {
        hints.push(("blog", 2.0));
    }
    if d.contains("shop") || d.contains("magaza") || d.contains("store") {
        hints.push(("ecommerce", 2.0));
    }
    if d.contains("docs") || d.contains("doc") || d.contains("dev") {
        hints.push(("documentation", 1.0));
    }
    hints
}

/// Sayfayi site turune gore siniflandir.
pub fn classify(parsed: &ParsedPage, url: &str, domain: &str) -> String {
    let mut combined = String::new();
    combined.push_str(&parsed.title);
    combined.push(' ');
    combined.push_str(&parsed.description);
    for h in parsed.h1.iter().take(3) {
        combined.push(' ');
        combined.push_str(h);
    }
    // body'den ilk 3000 karakter (RAM'de islenir, saklanmaz)
    let body_sample: String = parsed.body_text.chars().take(3000).collect();
    combined.push(' ');
    combined.push_str(&body_sample);
    combined.push(' ');
    combined.push_str(url);
    let hay = fold(&combined);

    let mut scores: HashMap<&str, f64> = HashMap::new();
    for (ty, words) in signals() {
        let mut s = 0.0;
        for w in words {
            if hay.contains(&fold(w)) {
                s += 1.0;
            }
        }
        if s > 0.0 {
            scores.insert(ty, s);
        }
    }
    for (ty, bonus) in domain_hints(domain) {
        *scores.entry(ty).or_insert(0.0) += bonus;
    }

    // "business" jenerik oldugu icin ozel turler oncelikli
    let priority_order = [
        "restaurant", "hotel", "ecommerce", "news", "documentation", "education",
        "government", "forum", "nonprofit", "portfolio", "personal", "blog",
        "business", "community",
    ];
    let mut best: Option<(&str, f64)> = None;
    for ty in priority_order {
        if let Some(s) = scores.get(ty) {
            match best {
                Some((_, bs)) if bs >= *s => {}
                _ => best = Some((ty, *s)),
            }
        }
    }
    // Ozel tur yeterince gcl degilse business/unknown'a dusur
    if let Some((ty, s)) = best {
        if s >= 2.0 {
            return ty.to_string();
        }
        if s >= 1.0 && (ty == "business" || ty == "blog") {
            return ty.to_string();
        }
    }
    "unknown".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;

    fn page(title: &str, desc: &str, body: &str) -> ParsedPage {
        ParsedPage {
            title: title.into(),
            description: desc.into(),
            body_text: body.into(),
            ..Default::default()
        }
    }

    #[test]
    fn classifies_restaurant() {
        let p = page(
            "Örnek Döner Evi",
            "Samsun'da döner ve kebap",
            "Menümüzde döner, ızgara ve kebap çeşitleri bulunur. Rezervasyon için telefon.",
        );
        let t = classify(&p, "https://ornekdoner.com/", "ornekdoner.com");
        assert!(t == "restaurant" || t == "business", "aldığımız: {}", t);
    }

    #[test]
    fn classifies_education_by_domain() {
        let p = page("Fakülte", "", "Bölüm sayfamıza hoş geldiniz");
        let t = classify(&p, "https://www.omu.edu.tr/", "omu.edu.tr");
        assert_eq!(t, "education");
    }

    #[test]
    fn classifies_personal() {
        let p = page(
            "Ahmet'in Kişisel Sitesi",
            "",
            "Hakkımda: Bu benim kişisel web sayfam. My work ve projelerim.",
        );
        let t = classify(&p, "https://ahmet.example.com/", "ahmet.example.com");
        assert!(t == "personal" || t == "portfolio", "aldığımız: {}", t);
    }

    #[test]
    fn unknown_for_empty() {
        let p = page("", "", "");
        let t = classify(&p, "https://x.com/", "x.com");
        assert_eq!(t, "unknown");
    }

    #[test]
    fn url_parse_ok() {
        assert!(Url::parse("https://a.com/").is_ok());
    }
}
