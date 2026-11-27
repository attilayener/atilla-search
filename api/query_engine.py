"""Atilla Arama - Query Engine (kural tabanli).

Kullanicinin dogal dil sorgusunu analiz eder: intent, konu, ulke/sehir,
site turu, dil, kapsam. Crawler stratejisi uretir.

Moduler yapi: RuleBasedQueryEngine -> ileride LLMQueryEngine ile
degistirilebilir.
"""

from __future__ import annotations

import json
import re
import unicodedata
from pathlib import Path
from typing import Any

_DATA_PATH = Path(__file__).resolve().parent / "data" / "locations.json"
with open(_DATA_PATH, encoding="utf-8") as f:
    LOCATIONS: dict[str, Any] = json.load(f)

# ---------------------------------------------------------------------------
# Metin yardimcilari (Rust tarafindaki fold ile ayni davranis)
# ---------------------------------------------------------------------------

_TR_MAP = str.maketrans({
    "İ": "i", "I": "i", "ı": "i", "İ": "i",
    "ç": "c", "Ç": "c", "ğ": "g", "Ğ": "g",
    "ö": "o", "Ö": "o", "ş": "s", "Ş": "s",
    "ü": "u", "Ü": "u", "ß": "ss",
})


def fold(text: str) -> str:
    """Turkce-farkindal kucuk harf katlamasi (Rust textnorm::fold ile uyumlu)."""
    text = unicodedata.normalize("NFKC", text)
    text = text.translate(_TR_MAP)
    text = text.lower()
    # kalan birlestiren isaretleri kaldir
    text = "".join(c for c in unicodedata.normalize("NFD", text)
                   if not unicodedata.combining(c))
    return unicodedata.normalize("NFC", text)


STOPWORDS_TR = {
    "ve", "veya", "ile", "bir", "bu", "su", "o", "icin", "gibi", "olan",
    "olarak", "daha", "cok", "az", "en", "de", "da", "mi", "mi", "var",
    "yok", "her", "hangi", "nasil", "neden", "nicin", "kim", "ne",
    "dakiler", "deki", "da", "de", "ta", "te", "yap", "yapan",
}
STOPWORDS_EN = {
    "the", "a", "an", "and", "or", "of", "in", "on", "at", "to", "for",
    "with", "is", "are", "was", "were", "be", "it", "this", "that", "by",
    "from", "as", "but", "not", "have", "has", "do", "does", "will", "find",
    "search", "about", "list",
}
STOPWORDS_DE = {
    "der", "die", "das", "den", "dem", "des", "ein", "eine", "und", "oder",
    "mit", "von", "in", "an", "auf", "ist", "sind", "war", "zu", "zum",
    "zur", "bei", "nach", "nicht", "auch", "als", "ich", "suche",
}

ALL_STOPWORDS = STOPWORDS_TR | STOPWORDS_EN | STOPWORDS_DE

# Turkce ek kaliplari (yerel icin): "Samsun'daki", "Hamburg'da", ...
_LOCATIVE_RE = re.compile(
    r"^([a-z\u00c0-\u017f]+?)['\u2019]?(daki|deki|dakı|dekı|ta|te|da|de|nde|nda)$"
)


def tokenize(text: str) -> list[str]:
    return [t for t in re.split(r"[^\w]+", fold(text)) if len(t) >= 2]


def is_stopword(token: str) -> bool:
    return token in ALL_STOPWORDS


# ---------------------------------------------------------------------------
# Konum cikarimi
# ---------------------------------------------------------------------------

def _city_index() -> dict[str, tuple[str, str]]:
    """fold edilmis sehir/ilce adi -> (sehir anahtari, gorunen ad)."""
    idx: dict[str, tuple[str, str]] = {}
    for key, city in LOCATIONS["cities"].items():
        idx[fold(key)] = (key, city["region"])
        for alias in city.get("aliases", []):
            idx[fold(alias)] = (key, city["region"])
        for district in city.get("districts", []):
            idx[fold(district)] = (key, district)
    return idx


_CITY_INDEX = _city_index()


def extract_location(query: str) -> dict[str, Any] | None:
    """Sorgudan sehir/ilce/ulke cikarir. Yer bulamazsa None."""
    tokens = tokenize(query)
    # 2 token'li sehir adlari icin (19 mayis, st pauli)
    n = len(tokens)
    for i in range(n):
        two = " ".join(tokens[i : i + 2]) if i + 1 < n else None
        if two and two in _CITY_INDEX:
            key, name = _CITY_INDEX[two]
            city = LOCATIONS["cities"][key]
            country_key = city["country"]
            return {
                "city_key": key,
                "city": city["region"],
                "matched": name,
                "region": city["region"],
                "country_key": country_key,
                "country": LOCATIONS["countries"][country_key]["tr"],
                "lang": city["lang"],
                "bbox": city.get("osm_bbox"),
                "districts": city.get("districts", []),
            }
        if tokens[i] in _CITY_INDEX:
            key, name = _CITY_INDEX[tokens[i]]
            city = LOCATIONS["cities"][key]
            country_key = city["country"]
            return {
                "city_key": key,
                "city": city["region"],
                "matched": name,
                "region": city["region"],
                "country_key": country_key,
                "country": LOCATIONS["countries"][country_key]["tr"],
                "lang": city["lang"],
                "bbox": city.get("osm_bbox"),
                "districts": city.get("districts", []),
            }
    # ulke adi dogrudan gecmis mi
    folded = fold(query)
    for key, country in LOCATIONS["countries"].items():
        for name in [country["tr"], country["en"], country.get("de", ""), key]:
            if fold(name) in folded.split():
                return {
                    "city_key": None,
                    "city": None,
                    "matched": country["tr"],
                    "region": None,
                    "country_key": key,
                    "country": country["tr"],
                    "lang": country["lang"],
                    "bbox": None,
                    "districts": [],
                }
    return None


# ---------------------------------------------------------------------------
# Site turu cikarimi
# ---------------------------------------------------------------------------


def infer_site_types(query: str) -> list[str]:
    folded = fold(query)
    types: list[str] = []
    for site_type, words in LOCATIONS["site_type_keywords"].items():
        if any(fold(w) in folded for w in words):
            types.append(site_type)
    if "siteler" in folded or "site" in folded or "websiteleri" in folded:
        if not types:
            types = ["blog", "personal"]
    return types


# ---------------------------------------------------------------------------
# Konu cikarimi
# ---------------------------------------------------------------------------


def extract_topic(query: str, location: dict | None) -> list[str]:
    """Konum/advir kelimeleri atildiktan sonra kalan anlamlı terimler."""
    folded = fold(query)
    tokens = tokenize(query)
    drop = set()
    if location:
        drop.add(fold(location["matched"]))
        drop.add(fold(location.get("city") or ""))
        for d in location.get("districts", []):
            drop.add(fold(d))
    topic: list[str] = []
    for t in tokens:
        if t in drop or t in ALL_STOPWORDS:
            continue
        # "daki/deki/da/de" gibi yerel ekleri at
        if t in {"daki", "deki", "dakı", "dekı", "daki", "lardaki", "lerdeki", "daki"}:
            continue
        if t in ("siteler", "siteleri", "site", "sayfalari", "sayfalar"):
            continue
        if t not in topic:
            topic.append(t)
    return topic


def expand_topic(topic: list[str]) -> list[str]:
    """Es anlamlilarla crawl stratejisi terimlerini genisletir.

    Ek almış formları da eşleştirir: "donerciler" -> "doner" anahtarının
    eş anlamlıları (restoran, kebap...) eklenir.
    """
    expanded = list(topic)
    synonym_keys = {fold(k): v for k, v in LOCATIONS["topic_synonyms"].items()}
    for t in topic:
        for key, syns in synonym_keys.items():
            # birebir eslesme veya ek almış form (kok + en az 2 karakter ek)
            if t == key or (len(key) >= 4 and t.startswith(key)):
                for syn in syns:
                    f = fold(syn)
                    if f not in expanded:
                        expanded.append(f)
    return expanded


# ---------------------------------------------------------------------------
# Ana Interpreter
# ---------------------------------------------------------------------------


class RuleBasedQueryEngine:
    """Sorgu -> Interpretation + Strategy (kural tabanli, LLM'siz)."""

    def interpret(self, query: str, advanced: dict[str, Any] | None = None) -> dict[str, Any]:
        advanced = advanced or {}
        location = extract_location(query)
        topic = extract_topic(query, location)
        site_types = advanced.get("site_type") or infer_site_types(query)

        business_terms = {fold(t) for t in LOCATIONS["business_intent_terms"]}
        info_terms = {fold(t) for t in LOCATIONS["informational_intent_terms"]}
        topic_set = set(topic)

        if location and topic_set & business_terms:
            intent = "local_business_search"
        elif location:
            intent = "web_search"
        elif topic_set & info_terms:
            intent = "informational_search"
        elif topic_set & business_terms:
            intent = "local_business_search"
        else:
            intent = "web_search"

        # Kapsam (scope)
        scope = advanced.get("scope")
        if not scope:
            if location and intent == "local_business_search":
                scope = "LOCAL"
            elif location:
                scope = "TOPICAL"
            else:
                scope = "GLOBAL"

        # Dil
        language = advanced.get("language") or "auto"
        if language == "auto" and location:
            language = location["lang"]

        # Belirsizlik: isletme aramasi ama konum yok (spec 16)
        clarification = None
        if intent == "local_business_search" and not location and not advanced.get("city"):
            clarification = "Nerede aramak istiyorsunuz? (Tüm web / Ülke / Şehir-bölge)"

        country = location["country"] if location else None
        city = location["city"] if location else None
        region = location["region"] if location else None

        interpretation = {
            "intent": intent,
            "topic": topic,
            "country": country,
            "region": region,
            "city": city,
            "site_type": site_types,
            "language": language,
            "tld_filter": advanced.get("tld", []),
            "scope": scope,
            "geo_required": intent == "local_business_search",
            "clarification": clarification,
            "matched_location": location["matched"] if location else None,
        }

        strategy = self.build_strategy(interpretation, location, advanced)
        return {"interpreted": interpretation, "strategy": strategy}

    def build_strategy(
        self, interpretation: dict, location: dict | None, advanced: dict[str, Any] | None = None
    ) -> dict[str, Any]:
        advanced = advanced or {}
        seed_sources = ["osm", "commoncrawl", "sitemap", "discovered_links"]
        target_terms = expand_topic(interpretation["topic"])
        location_terms: list[str] = []
        if location:
            location_terms.append(fold(location["city"] or location["matched"]))
            for d in location.get("districts", []):
                location_terms.append(fold(d))
            if location.get("country"):
                location_terms.append(fold(location["country"]))

        scope = interpretation["scope"]
        strategy = {
            "seed_sources": seed_sources,
            "target_regions": [location["region"]] if location else [],
            "target_terms": target_terms,
            "location_terms": location_terms,
            "preferred_site_types": interpretation["site_type"],
            "language": interpretation["language"] if interpretation["language"] != "auto" else None,
            "tld_filter": interpretation.get("tld_filter", []),
            "max_depth": advanced.get("max_depth", 3),
            "max_pages": advanced.get("max_pages", 1000),
            "scope": scope,
            "blocked_domains": [],
            "min_link_priority": 20.0 if scope == "LOCAL" else 8.0,
        }
        return strategy
