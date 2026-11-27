"""Atilla Arama - Discovery Engine (Python tarafi).

Kaynaklar:
  - OSM Overpass: LOCAL aramalarda website tag'i tasiyan isletmeler
  - Common Crawl index: aday URL/domain kesfi (uzaktan, indirmesiz)
  - Sitemap: tohum domain'lerin sitemap.xml'i (Rust tarafinda da desteklenir)

Bulunan URL'ler normalize edilip dedupe edilip SQLite frontier'a yazilir.
Common Crawl sonuclari DOGRUDAN index'e yazilmaz; frontier -> crawler akisi
izlenir (spec 24).
"""

from __future__ import annotations

import asyncio
import json
import re
import urllib.parse
from typing import Any

import httpx

from . import db as dbm
from .query_engine import fold

OVERPASS_QUERY = """
[out:json][timeout:{timeout}];
area["name"="{area_name}"]->.a;
(
  nwr(area.a)["website"];
  nwr(area.a)["contact:website"];
);
out center {limit};
"""

# Mirror sirasi: once hizli ve guvenilir olanlar
DEFAULT_OVERPASS_ENDPOINTS = [
    "https://maps.mail.ru/osm/tools/overpass/api/interpreter",
    "https://overpass-api.de/api/interpreter",
    "https://overpass.kumi.systems/api/interpreter",
    "https://overpass.private.coffee/api/interpreter",
]

BROWSER_UA = (
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AtillaSearch/0.1 "
    "(arama motoru; yalnizca text/html tarar)"
)

TRACKING_PARAMS = {
    "utm_source", "utm_medium", "utm_campaign", "utm_term", "utm_content",
    "gclid", "fbclid", "msclkid", "mc_cid", "mc_eid", "ref", "ref_src",
    "ref_url", "fb_ref", "igshid", "si", "spm", "scm", "_ga", "_gl",
}

BLOCKED_EXTENSIONS = {
    "jpg", "jpeg", "png", "gif", "webp", "svg", "bmp", "tif", "tiff", "avif",
    "ico", "mp4", "webm", "mov", "avi", "mkv", "mp3", "wav", "ogg", "flac",
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "zip", "rar", "7z",
    "tar", "gz", "exe", "msi", "apk", "dmg", "iso",
}


def normalize_url(url: str) -> str | None:
    """URL'yi normalize et; gecersiz/engelli ise None."""
    url = url.strip()
    if not url or url.startswith(("mailto:", "tel:", "javascript:", "data:")):
        return None
    if not url.startswith(("http://", "https://")):
        url = "https://" + url
    try:
        p = urllib.parse.urlsplit(url)
    except ValueError:
        return None
    if p.scheme not in ("http", "https") or not p.netloc:
        return None
    host = p.netloc.lower()
    if host.startswith("www."):
        host = host[4:]
    # port temizligi
    if ":" in host:
        host, port = host.rsplit(":", 1)
        if port in ("80", ""):
            pass
        else:
            host = f"{host}:{port}"
    # tracking parametrelerini at, kalanlari sirala
    query = ""
    if p.query:
        pairs = [
            (k, v)
            for k, v in urllib.parse.parse_qsl(p.query, keep_blank_values=True)
            if k.lower() not in TRACKING_PARAMS and not k.lower().startswith("utm_")
        ]
        pairs.sort()
        query = urllib.parse.urlencode(pairs)
    path = p.path or "/"
    if len(path) > 1 and path.endswith("/"):
        path = path.rstrip("/")
    # uzanti kontrolu
    ext = path.rsplit(".", 1)[-1].lower() if "." in path.rsplit("/", 1)[-1] else ""
    if ext in BLOCKED_EXTENSIONS:
        return None
    return urllib.parse.urlunsplit(("https" if p.scheme == "https" else "http", host, path, query, ""))


def registrable_domain(url: str) -> str | None:
    try:
        host = urllib.parse.urlsplit(url).netloc.lower()
    except ValueError:
        return None
    if ":" in host:
        host = host.split(":", 1)[0]
    if not host:
        return None
    labels = host.split(".")
    multi = {"com", "org", "net", "gov", "edu", "co", "k12", "bel", "av", "dr", "ac"}
    if len(labels) >= 3 and labels[-1].isalpha() and len(labels[-1]) == 2 and labels[-2] in multi:
        return ".".join(labels[-3:])
    if len(labels) >= 2:
        return ".".join(labels[-2:])
    return host


# ---------------------------------------------------------------------------
# OSM / Overpass
# ---------------------------------------------------------------------------


def _osm_query(area_name: str, timeout_s: int, limit: int) -> str:
    return OVERPASS_QUERY.format(timeout=timeout_s, area_name=area_name, limit=limit)


async def osm_discovery(
    cfg: dict, interpretation: dict, strategy: dict
) -> list[dict]:
    """Sehir icinde website'i olan isletmeleri Overpass'ten ceker."""
    city = interpretation.get("city") or (strategy.get("target_regions") or [None])[0]
    if not city:
        return []
    endpoints = cfg.get("discovery", {}).get(
        "overpass_endpoints", DEFAULT_OVERPASS_ENDPOINTS
    )
    timeout = cfg.get("discovery", {}).get("overpass_timeout_seconds", 20)
    limit = cfg.get("discovery", {}).get("overpass_max_results", 300)
    query = _osm_query(city, timeout, limit)

    async with httpx.AsyncClient(
        timeout=httpx.Timeout(timeout + 5),
        headers={"User-Agent": BROWSER_UA},
        follow_redirects=True,
    ) as client:
        for endpoint in endpoints:
            try:
                resp = await client.post(endpoint, data={"data": query})
                if resp.status_code != 200:
                    continue
                data = resp.json()
            except (httpx.HTTPError, ValueError):
                continue
            items: list[dict] = []
            for el in data.get("elements", []):
                tags = el.get("tags", {})
                website = tags.get("website") or tags.get("contact:website")
                if not website:
                    continue
                # coklu website (; ile ayrilmis)
                for w in website.split(";"):
                    w = w.strip()
                    if not w:
                        continue
                    url = normalize_url(w)
                    if not url:
                        continue
                    domain = registrable_domain(url)
                    if not domain:
                        continue
                    lat = (el.get("center") or el).get("lat")
                    lon = (el.get("center") or el).get("lon")
                    items.append(
                        {
                            "url": url,
                            "domain": domain,
                            "priority": 90.0,
                            "depth": 0,
                            "source": "osm",
                            "geo_lat": lat,
                            "geo_lon": lon,
                            "name": tags.get("name", ""),
                        }
                    )
            return items
    return []


# ---------------------------------------------------------------------------
# Common Crawl
# ---------------------------------------------------------------------------

async def commoncrawl_discovery(
    cfg: dict,
    interpretation: dict,
    strategy: dict,
    seed_domains: list[str] | None = None,
) -> list[dict]:
    """Common Crawl URL index'inden aday URL'ler (CDX API, uzaktan sorgu).

    Strateji:
      1. Yerel kapsam: kurumsal desenler (*.{sehir}.bel.tr, *.{sehir}.gov.tr)
      2. Bilinen tohum domain'ler (OSM'den): url={domain} ile o sitenin
         gecmisten bilinen sayfalari (derin sayfalar dahil)
      3. Konu terimleri: *.{terim}.{tld} desenleri

    Sonuclar frontier'a girer, index'e DOGRUDAN yazilmaz (spec 24).
    Yalnizca mime=text/html olan URL'ler kabul edilir.
    """
    collinfo = cfg.get("discovery", {}).get(
        "commoncrawl_collinfo_url", "https://index.commoncrawl.org/collinfo.json"
    )
    timeout = cfg.get("discovery", {}).get("commoncrawl_timeout_seconds", 25)
    max_urls = cfg.get("discovery", {}).get("commoncrawl_max_urls", 2000)

    # Desenleri olustur
    patterns: list[str] = []
    city = interpretation.get("city")
    if city:
        city_f = fold(city)
        patterns.append(f"*.{city_f}.bel.tr")
        patterns.append(f"*.{city_f}.gov.tr")
    for term in (strategy.get("target_terms") or [])[:2]:
        t = fold(term)
        if len(t) >= 4:
            patterns.append(f"*.{t}.com.tr")
            patterns.append(f"*.{t}.com")
    domain_queries = list(seed_domains or [])[:10]

    if not patterns and not domain_queries:
        return []

    async with httpx.AsyncClient(
        timeout=httpx.Timeout(timeout),
        headers={"User-Agent": BROWSER_UA},
        follow_redirects=True,
    ) as client:
        # guncel koleksiyon idsini bul
        try:
            resp = await client.get(collinfo)
            resp.raise_for_status()
            collections = resp.json()
        except (httpx.HTTPError, ValueError):
            return []
        if not collections:
            return []
        cdx = collections[0].get("cdx-api")
        if not cdx:
            return []

        found: list[dict] = []
        seen: set[str] = set()

        async def query_index(params: dict) -> list[str]:
            """CDX sorgusu; yalnizca text/html URL'leri dondurur."""
            try:
                r = await client.get(cdx, params=params)
                if r.status_code != 200:
                    return []
                urls: list[str] = []
                for line in r.text.splitlines():
                    line = line.strip()
                    if not line.startswith("{"):
                        continue
                    try:
                        rec = json.loads(line)
                    except json.JSONDecodeError:
                        continue
                    mime = rec.get("mime") or ""
                    if mime and "html" not in mime:
                        continue
                    u = rec.get("url", "")
                    if u.startswith(("http://", "https://")):
                        urls.append(u)
                return urls
            except httpx.HTTPError:
                return []

        # 1-2) desen ve domain sorgulari
        for pattern in patterns[:6]:
            if len(found) >= max_urls:
                break
            raw_urls = await query_index(
                {"url": pattern, "output": "json", "limit": min(max_urls, 500)}
            )
            for raw in raw_urls:
                if len(found) >= max_urls:
                    break
                url = normalize_url(raw)
                if not url or url in seen:
                    continue
                domain = registrable_domain(url)
                if not domain:
                    continue
                seen.add(url)
                found.append(
                    {
                        "url": url,
                        "domain": domain,
                        "priority": 55.0,
                        "depth": 0,
                        "source": "commoncrawl",
                        "geo_lat": None,
                        "geo_lon": None,
                    }
                )

        # 3) tohum domain'lerin gecmisten bilinen sayfalari
        for domain in domain_queries:
            if len(found) >= max_urls:
                break
            raw_urls = await query_index(
                {"url": domain, "output": "json", "limit": 200}
            )
            for raw in raw_urls:
                if len(found) >= max_urls:
                    break
                url = normalize_url(raw)
                if not url or url in seen:
                    continue
                d = registrable_domain(url) or domain
                seen.add(url)
                found.append(
                    {
                        "url": url,
                        "domain": d,
                        "priority": 70.0,  # OSM'den gelen isletme siteleri
                        "depth": 0,
                        "source": "commoncrawl",
                        "geo_lat": None,
                        "geo_lon": None,
                    }
                )
        return found


# ---------------------------------------------------------------------------
# Sitemap (Python tarafi; tohum domain'ler icin)
# ---------------------------------------------------------------------------


async def sitemap_discovery(seed_domains: list[str], max_urls: int = 500) -> list[dict]:
    loc_re = re.compile(r"<loc>\s*([^<]+?)\s*</loc>")
    out: list[dict] = []
    async with httpx.AsyncClient(
        timeout=httpx.Timeout(15),
        headers={"User-Agent": "AtillaSearch/0.1 (sitemap discovery)"},
        follow_redirects=True,
    ) as client:
        for domain in seed_domains[:10]:
            origin = f"https://{domain}"
            sitemap_urls: list[str] = []
            try:
                robots = await client.get(f"{origin}/robots.txt")
                if robots.status_code == 200:
                    for line in robots.text.splitlines():
                        if line.lower().startswith("sitemap:"):
                            sitemap_urls.append(line.split(":", 1)[1].strip())
            except httpx.HTTPError:
                pass
            sitemap_urls.append(f"{origin}/sitemap.xml")
            for sm in sitemap_urls[:3]:
                try:
                    resp = await client.get(sm)
                    resp.raise_for_status()
                except httpx.HTTPError:
                    continue
                if "xml" not in resp.headers.get("content-type", "xml"):
                    continue
                for loc in loc_re.findall(resp.text)[:max_urls]:
                    url = normalize_url(loc)
                    if not url:
                        continue
                    d = registrable_domain(url)
                    if not d:
                        continue
                    out.append(
                        {
                            "url": url,
                            "domain": d,
                            "priority": 60.0,
                            "depth": 0,
                            "source": "sitemap",
                            "geo_lat": None,
                            "geo_lon": None,
                        }
                    )
    return out


# ---------------------------------------------------------------------------
# Web arama tohumlari (Google CSE / SearXNG / Brave / DuckDuckGo)
# ---------------------------------------------------------------------------

_DDG_UDDG_RE = re.compile(r"uddg=([^&\"'<\s]+)")


def _websearch_query(interpretation: dict, strategy: dict) -> str:
    """Arama motoruna gonderilecek sorgu metnini olustur.

    Konu terimleri + (yerel aramada) sehir. Stratejideki genisletilmis
    es anlamlilarin hepsini degil, ilk birkacini kullanir (arama motoru
    uzun sorgulari sevmez).
    """
    terms = [t for t in (strategy.get("target_terms") or []) if t][:4]
    city = interpretation.get("city") or interpretation.get("region")
    parts = terms + ([city] if city else [])
    return " ".join(parts).strip()


def _select_websearch_backend(cfg: dict) -> str:
    """config'e gore backend secimi. 'auto': anahtarli olanlar once,
    hicbiri yoksa anahtarsiz DuckDuckGo."""
    d = cfg.get("discovery", {})
    backend = str(d.get("websearch_backend") or "auto").strip().lower()
    if backend in ("off", "disabled", "false", "no"):
        return "off"
    if backend != "auto":
        return backend
    if d.get("google_api_key") and d.get("google_cx"):
        return "google"
    if d.get("searxng_url"):
        return "searxng"
    if d.get("brave_api_key"):
        return "brave"
    return "duckduckgo"


async def _ws_google(cfg: dict, query: str, max_results: int, timeout: float) -> list[str]:
    """Google Custom Search JSON API (resmi; API key + CX gerekir)."""
    d = cfg["discovery"]
    async with httpx.AsyncClient(timeout=timeout, headers={"User-Agent": BROWSER_UA}) as client:
        resp = await client.get(
            "https://www.googleapis.com/customsearch/v1",
            params={
                "key": d["google_api_key"],
                "cx": d["google_cx"],
                "q": query,
                "num": min(max_results, 10),  # API siniri
            },
        )
        resp.raise_for_status()
        data = resp.json()
    return [it["link"] for it in data.get("items", []) if it.get("link")]


async def _ws_duckduckgo(cfg: dict, query: str, max_results: int, timeout: float) -> list[str]:
    """DuckDuckGo HTML arayuzu (anahtar gerektirmez).

    Sonuc linkleri iki formatta olabilir: eski /l/?uddg=<encoded> yonlendirmesi
    veya yeni dogrudan href. Ikisi de cozulur. Not: resmi bir API degildir;
    HTML formati degisirse bozulur (pluggable yapi icinde degistirilebilir).
    """
    async with httpx.AsyncClient(
        timeout=timeout,
        headers={"User-Agent": BROWSER_UA},
        follow_redirects=True,
    ) as client:
        resp = await client.post("https://html.duckduckgo.com/html/", data={"q": query})
        if resp.status_code != 200:
            return []
    return _parse_ddg_html(resp.text)[:max_results]


# Sonuc linki: <a ... class="result__a" ... href="URL">...</a>
_DDG_RESULT_A_RE = re.compile(
    r'<a[^>]*class="[^"]*result__a[^"]*"[^>]*href="([^"]+)"', re.IGNORECASE
)


def _ddg_resolve(href: str) -> str | None:
    """Bir DDG sonuc href'ini gercek URL'ye cevirir.

    - Eski format: //duckduckgo.com/l/?uddg=<encoded>&rut=... -> uddg cozulur
    - Yeni format: dogrudan https://... linki
    - DDG ic sayfalari (yardim, ayarlar...) -> None
    """
    href = href.strip()
    if "uddg=" in href:
        m = _DDG_UDDG_RE.search(href)
        if m:
            return urllib.parse.unquote(m.group(1))
    if href.startswith("//"):
        href = "https:" + href
    host = (urllib.parse.urlparse(href).hostname or "").lower()
    if not host or host.endswith("duckduckgo.com"):
        return None
    if not href.startswith(("http://", "https://")):
        return None
    return href


def _parse_ddg_html(html: str) -> list[str]:
    """DDG HTML yanitindan sonuc URL'lerini cikarir (eski + yeni format)."""
    urls: list[str] = []
    seen: set[str] = set()
    for m in _DDG_RESULT_A_RE.finditer(html):
        url = _ddg_resolve(m.group(1))
        if url is None:
            continue
        host = (urllib.parse.urlparse(url).hostname or "").lower()
        if "duckduckgo.com" in host or "google.com" in host:
            continue
        if url not in seen:
            seen.add(url)
            urls.append(url)
    return urls


async def _ws_searxng(cfg: dict, query: str, max_results: int, timeout: float) -> list[str]:
    """SearXNG (lokal metasearch; Google+Bing+DDG birlestirir, JSON API)."""
    base = str(cfg["discovery"]["searxng_url"]).rstrip("/")
    async with httpx.AsyncClient(timeout=timeout, headers={"User-Agent": BROWSER_UA}) as client:
        resp = await client.get(
            f"{base}/search", params={"q": query, "format": "json"}
        )
        resp.raise_for_status()
        data = resp.json()
    return [r["url"] for r in data.get("results", []) if r.get("url")]


async def _ws_brave(cfg: dict, query: str, max_results: int, timeout: float) -> list[str]:
    """Brave Search API (resmi; X-Subscription-Token gerekir)."""
    async with httpx.AsyncClient(timeout=timeout) as client:
        resp = await client.get(
            "https://api.search.brave.com/res/v1/web/search",
            params={"q": query, "count": min(max_results, 20)},
            headers={
                "Accept": "application/json",
                "X-Subscription-Token": cfg["discovery"]["brave_api_key"],
                "User-Agent": BROWSER_UA,
            },
        )
        resp.raise_for_status()
        data = resp.json()
    return [
        r["url"]
        for r in data.get("web", {}).get("results", [])
        if r.get("url")
    ]


_WEBSEARCH_BACKENDS = {
    "google": _ws_google,
    "duckduckgo": _ws_duckduckgo,
    "searxng": _ws_searxng,
    "brave": _ws_brave,
}


async def websearch_discovery(
    cfg: dict, interpretation: dict, strategy: dict
) -> tuple[list[dict], str]:
    """Web arama motorundan tohum URL'leri.

    Donus: (items, backend_adi). items frontier formatinda; oncelik 95 —
    OSM (90) uzerinde, cunku tohumlar gercek bir arama motorunun ilgililik
    karariyla secilmistir. Ardindan recursive link kesfi devralir.
    """
    d = cfg.get("discovery", {})
    if not d.get("websearch_enabled", True):
        return [], "off"
    backend = _select_websearch_backend(cfg)
    if backend == "off":
        return [], "off"
    query = _websearch_query(interpretation, strategy)
    if not query:
        return [], backend
    fetch = _WEBSEARCH_BACKENDS.get(backend)
    if fetch is None:
        return [], "off"
    max_results = int(d.get("websearch_max_results", 10))
    timeout = float(d.get("websearch_timeout_seconds", 15))
    raw_urls = await fetch(cfg, query, max_results, timeout)
    items: list[dict] = []
    for url in raw_urls[:max_results]:
        u = normalize_url(url)
        if not u:
            continue
        dom = registrable_domain(u)
        if not dom:
            continue
        items.append(
            {
                "url": u,
                "domain": dom,
                "priority": 95.0,
                "depth": 0,
                "source": "websearch",
                "geo_lat": None,
                "geo_lon": None,
            }
        )
    return items, backend


# ---------------------------------------------------------------------------
# Ana discovery akisi
# ---------------------------------------------------------------------------


async def run_discovery(
    cfg: dict, conn, crawl_id: str, interpretation: dict, strategy: dict
) -> dict:
    """Tum keşif kaynaklarini calistirir, frontier'a yazar. Ozet dondurur."""
    # Rust motoru bu anahtarin degerini DUVARCIK crawl_id olarak karsilastirir
    conn.execute(
        "INSERT INTO stats (key, value) VALUES ('discovery_active', ?) "
        "ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (crawl_id,),
    )
    conn.commit()
    dbm.emit_event(
        conn,
        "DISCOVERY",
        data={"message": "Keşif kaynakları sorgulanıyor (web araması / OSM / Common Crawl / sitemap)"},
    )

    summary = {"websearch": 0, "osm": 0, "commoncrawl": 0, "sitemap": 0, "total_added": 0}

    # Web arama tohumlari (en yuksek ilgililik sinyali: gercek bir arama
    # motorunun konu secimi). Konu disi sitelere (DarkOrbit gibi) siramayi
    # azaltan ilk etap cozum.
    ws_items: list[dict] = []
    ws_backend = "off"
    if _select_websearch_backend(cfg) != "off":
        try:
            ws_items, ws_backend = await websearch_discovery(cfg, interpretation, strategy)
        except Exception as e:  # noqa: BLE001 - keşif hatası crawl'i durdurmamali
            dbm.emit_event(conn, "DISCOVERY", data={"error": f"Web arama: {e}"})
        if ws_items:
            added = dbm.push_seed_urls(conn, crawl_id, ws_items)
            summary["websearch"] = added
            dbm.emit_event(
                conn,
                "QUEUE_ADD",
                data={
                    "source": "websearch",
                    "backend": ws_backend,
                    "count": added,
                    "message": f"Web aramadan ({ws_backend}) {added} tohum URL eklendi",
                },
            )

    # OSM (LOCAL kapsamda oncelikli)
    osm_items: list[dict] = []
    if interpretation.get("scope") in ("LOCAL", "TOPICAL") and interpretation.get("city"):
        try:
            osm_items = await osm_discovery(cfg, interpretation, strategy)
        except Exception as e:  # noqa: BLE001 - keşif hatasi crawl'i durdurmamali
            dbm.emit_event(conn, "DISCOVERY", data={"error": f"OSM: {e}"})
        if osm_items:
            added = dbm.push_seed_urls(conn, crawl_id, osm_items)
            summary["osm"] = added
            dbm.emit_event(
                conn,
                "QUEUE_ADD",
                data={"source": "osm", "count": added, "message": f"OSM'den {added} işletme URL'si eklendi"},
            )

    # Common Crawl (OSM + web arama domain'leriyle genisletilmis)
    try:
        seed_domains = sorted(
            {it["domain"] for it in osm_items} | {it["domain"] for it in ws_items}
        )
        cc_items = await commoncrawl_discovery(
            cfg, interpretation, strategy, seed_domains=seed_domains
        )
    except Exception as e:  # noqa: BLE001
        cc_items = []
        dbm.emit_event(conn, "DISCOVERY", data={"error": f"Common Crawl: {e}"})
    if cc_items:
        added = dbm.push_seed_urls(conn, crawl_id, cc_items)
        summary["commoncrawl"] = added
        dbm.emit_event(
            conn,
            "QUEUE_ADD",
            data={"source": "commoncrawl", "count": added, "message": f"Common Crawl'dan {added} aday URL eklendi"},
        )

    # Sitemap: OSM + web aramadan gelen domain'ler icin (ilk 10)
    seed_domains: list[str] = []
    try:
        rows = conn.execute(
            "SELECT DISTINCT domain FROM frontier WHERE crawl_id = ? AND source IN ('osm', 'websearch') LIMIT 10",
            (crawl_id,),
        ).fetchall()
        seed_domains = [r["domain"] for r in rows]
    except Exception:  # noqa: BLE001
        pass
    if seed_domains:
        try:
            sm_items = await sitemap_discovery(seed_domains, max_urls=300)
        except Exception:  # noqa: BLE001
            sm_items = []
        if sm_items:
            added = dbm.push_seed_urls(conn, crawl_id, sm_items)
            summary["sitemap"] = added
            dbm.emit_event(
                conn,
                "QUEUE_ADD",
                data={"source": "sitemap", "count": added, "message": f"Sitemap'ten {added} URL eklendi"},
            )

    # Kefis hic URL uretmediyse en azindan bir guvenli tohum: region sayfasi yok;
    # bos frontier ile crawl LinkDiscovery ile beslenemez -> bilgi notu
    counts = dbm.frontier_counts(conn, crawl_id)
    if counts.get("total", 0) == 0:
        dbm.emit_event(
            conn,
            "DISCOVERY",
            data={
                "message": "Keşif kaynakları URL bulamadı; crawl yalnızca link keşfiyle ilerleyecek. "
                "Gelişmiş ayarlardan tohum URL/domain ekleyebilirsiniz."
            },
        )

    summary["total_added"] = (
        summary["websearch"] + summary["osm"] + summary["commoncrawl"] + summary["sitemap"]
    )
    dbm.emit_event(
        conn,
        "DISCOVERY",
        data={"message": f"Keşif tamamlandı: +{summary['total_added']} URL", "summary": summary},
    )
    conn.execute("DELETE FROM stats WHERE key = 'discovery_active'")
    conn.commit()
    return summary
