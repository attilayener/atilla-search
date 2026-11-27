//! Metin normalizasyonu: Turkiye Almancasi ve Ingilizceyi destekleyen
//! case-folding, token'leme, hafif stemming ve stop-word listeleri.
//!
//! Onemli: ayni `fold` fonksiyonu hem indeksleme hem sorgu tarafinda
//! kullanilir; boylece Turkce karakterler tutarli eslesir.
//! KAYNAK KODU TAMAMIYLE ASCII: Tur karakterleri \u{} escape olarak yazilir.

use unicode_normalization::UnicodeNormalization;

/// Turkce-farkindal case fold: NFKC + Turkce karakterler ASCII'ye katlanir
/// (arama amacli: "donerci" ile "dönerci" eslesir, "ISTANBUL" = "İstanbul").
/// Sonucta birlestiren isaretler kaldirilir.
pub fn fold(s: &str) -> String {
    let nfkc: String = s.nfkc().collect();
    let mut out = String::with_capacity(nfkc.len());
    for c in nfkc.chars() {
        match c {
            '\u{0130}' => out.push('i'),  // İ (I with dot above)
            'I' => out.push('i'),          // buyuk I -> i (Turkish arama eslesmesi)
            '\u{0131}' => out.push('i'),   // ı (dotless i)
            '\u{00DF}' => out.push_str("ss"), // eszett
            '\u{FB01}' => out.push_str("fi"), // fi ligature
            '\u{FB02}' => out.push_str("fl"), // fl ligature
            '\u{00F0}' => out.push('d'),   // eth
            '\u{00FE}' => out.push('t'),   // thorn
            '\u{0142}' => out.push('l'),   // l with stroke
            '\u{0141}' => out.push('l'),
            _ => out.extend(c.to_lowercase()),
        }
    }
    // Kalan birlestiren isaretleri temizle (c→c-cedilla gibi acilimlardan)
    out.nfkd()
        .filter(|c| !is_combining(*c))
        .collect::<String>()
        .nfkc()
        .collect()
}

fn is_combining(c: char) -> bool {
    // Mn + Mc kategorilerine dusen yaygin araliklar (unicode crate istemeden)
    matches!(c as u32,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A
        | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC | 0x0900..=0x0903
        | 0x093A..=0x093C | 0x0941..=0x0948 | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF
        | 0x20D0..=0x20F0 | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F)
}

/// Metni token'lara bol: alfanumerik olmayanlardan ayir, fold et,
/// 1 karakterlik token'lari at.
pub fn tokenize(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|p| !p.is_empty())
        .map(fold)
        .filter(|t| t.chars().count() >= 2)
        .collect()
}

/// Token seti (tekrarsiz).
pub fn token_set(s: &str) -> std::collections::HashSet<String> {
    tokenize(s).into_iter().collect()
}

/// Hafif Turkce stemmer: yaygin ekleri uzunluga dikkat ederek soyar.
/// Kelime once fold edilir (ASCII katlama), ekler de katlanmis biçimdedir.
/// Moduler katmandir; ileride frostem/ML ile degistirilebilir.
pub fn light_stem_tr(word: &str) -> String {
    let word = &fold(word);
    const SUFFIXES: &[&str] = &[
        // uzun ekler (kok >= 3 karakter kalmali)
        "larindan", "lerinden", "larimizdan", "lerimizden", "larindaki",
        "lerindeki", "larimizin", "lerimizin", "lariniz", "leriniz",
        "larinin", "lerinin", "larina", "lerine", "larimiz", "lerimiz",
        "larinda", "lerinde",
        "indan", "inden", "undan", "unden",
        // kisa ekler (kok >= 5 karakter kalmali)
        "lar", "ler", "imiz", "unuz", "dan", "den", "tan", "ten",
        "nin", "nun", "da", "de", "ta", "te", "in", "un",
        "si", "su", "ya", "ye", "i", "u", "s",
    ];
    let mut best: Option<&str> = None;
    for suf in SUFFIXES {
        if word.ends_with(suf) {
            let stem_len = word.len() - suf.len();
            // Kisa ekler icin kok en az 5, uzun ekler icin en az 3 karakter kalmali
            let min_stem = if suf.len() <= 2 { 5 } else { 3 };
            if stem_len >= min_stem {
                // En uzun eslesen ek kazanir (en kisa kok)
                match best {
                    Some(b) if b.len() >= suf.len() => {}
                    _ => best = Some(suf),
                }
            }
        }
    }
    match best {
        Some(suf) => word[..word.len() - suf.len()].to_string(),
        None => word.to_string(),
    }
}

/// Bir token'in olasi stem varyantlari (arama genisletme).
pub fn stem_variants(word: &str) -> Vec<String> {
    let mut v = vec![word.to_string()];
    let s = light_stem_tr(word);
    if s != word && s.chars().count() >= 3 {
        v.push(s);
    }
    v
}

pub const STOPWORDS_TR: &[&str] = &[
    "ve", "veya", "ile", "bir", "bu", "\u{15f}u", "o", "i\u{e7}in", "gibi",
    "olan", "olarak", "daha", "\u{e7}ok", "az", "en", "de", "da", "mi",
    "m\u{131}", "mu", "m\u{fc}", "var", "yok", "her", "hangi", "nas\u{131}l",
    "neden", "ni\u{e7}in", "kim", "ne",
    "the", "and",
];

pub const STOPWORDS_EN: &[&str] = &[
    "the", "a", "an", "and", "or", "of", "in", "on", "at", "to", "for", "with",
    "is", "are", "was", "were", "be", "been", "it", "this", "that", "by", "from",
    "as", "but", "not", "have", "has", "had", "do", "does", "did", "will",
];

pub const STOPWORDS_DE: &[&str] = &[
    "der", "die", "das", "den", "dem", "des", "ein", "eine", "einer", "eines",
    "und", "oder", "mit", "von", "in", "an", "auf", "ist", "sind", "war",
    "waren", "zu", "zum", "zur", "bei", "nach", "nicht", "auch", "als",
];

pub fn is_stopword(token: &str) -> bool {
    let f = fold(token);
    STOPWORDS_TR.contains(&f.as_str())
        || STOPWORDS_EN.contains(&f.as_str())
        || STOPWORDS_DE.contains(&f.as_str())
}

/// Basit dil tahmini: stop-word ve karakter sikligina dayali heuristic.
pub fn detect_language(text: &str) -> String {
    let toks = tokenize(&text[..text.len().min(4000)]);
    let mut tr = 0usize;
    let mut en = 0usize;
    let mut de = 0usize;
    let turkish_chars = text
        .chars()
        .filter(|c| "\u{e7}\u{111}\u{131}\u{f6}\u{15f}\u{fc}\u{c7}\u{110}\u{130}\u{d6}\u{15e}\u{dc}".contains(*c))
        .count();
    for t in &toks {
        if STOPWORDS_TR.contains(&t.as_str()) {
            tr += 1;
        }
        if STOPWORDS_EN.contains(&t.as_str()) {
            en += 1;
        }
        if STOPWORDS_DE.contains(&t.as_str()) {
            de += 1;
        }
    }
    tr += turkish_chars.min(10);
    if tr >= en && tr >= de && tr > 0 {
        "tr".into()
    } else if de > en && de > 0 {
        "de".into()
    } else if en > 0 {
        "en".into()
    } else if turkish_chars > 0 {
        "tr".into()
    } else {
        "unknown".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_turkish() {
        assert_eq!(fold("SAMSUN"), "samsun");
        assert_eq!(fold("\u{0130}stanbul"), "istanbul");
        assert_eq!(fold("ISTANBUL"), "istanbul"); // buyuk I da i'ye katlanir
        assert_eq!(fold("\u{0130}"), "i");
        assert_eq!(fold("I"), "i");
        assert_eq!(fold("\u{0131}"), "i"); // dotless i
        assert_eq!(fold("\u{00c7}ar\u{15f}amba"), "carsamba"); // diyakritik katlama
        assert_eq!(fold("d\u{f6}nerci"), "donerci");
        assert_eq!(fold("Stra\u{00df}e"), "strasse");
    }

    #[test]
    fn tokenize_splits() {
        assert_eq!(
            tokenize("Samsun'daki d\u{f6}nerciler"),
            vec!["samsun", "daki", "donerciler"]
        );
        assert_eq!(
            tokenize("Python websocket tutorial"),
            vec!["python", "websocket", "tutorial"]
        );
    }

    #[test]
    fn stem_variants_araba() {
        assert_eq!(light_stem_tr("arabalar"), "araba");
        assert_eq!(light_stem_tr("araban\u{131}n"), "araba");
        assert_eq!(light_stem_tr("arabaya"), "araba");
        assert_eq!(light_stem_tr("arabadan"), "araba");
        assert_eq!(light_stem_tr("d\u{f6}nerciler"), "donerci");
        // Kisa koklu kelimeyi asiri soymamali
        assert_eq!(light_stem_tr("samsun"), "samsun");
    }

    #[test]
    fn detect_lang() {
        assert_eq!(
            detect_language("Bu bir deneme metnidir ve T\u{fc}rk\u{e7}e yaz\u{131}lm\u{131}\u{15f}t\u{131}r."),
            "tr"
        );
        assert_eq!(
            detect_language("This is a test and it is written in English."),
            "en"
        );
    }
}
