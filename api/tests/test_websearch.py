"""Web arama tohum kaynagi testleri (ag bagimliligi YOK — saf fonksiyonlar)."""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent.parent))

from api.discovery import (  # noqa: E402
    _parse_ddg_html,
    _select_websearch_backend,
    _websearch_query,
)


def test_backend_auto_prefers_keyed_backends():
    # Anahtar yok -> anahtarsiz DuckDuckGo
    assert _select_websearch_backend({"discovery": {}}) == "duckduckgo"
    # Google anahtari var -> google
    cfg = {"discovery": {"google_api_key": "k", "google_cx": "c"}}
    assert _select_websearch_backend(cfg) == "google"
    # SearXNG URL var (google yok) -> searxng
    cfg = {"discovery": {"searxng_url": "http://localhost:8888"}}
    assert _select_websearch_backend(cfg) == "searxng"
    # Brave anahtari var (digerleri yok) -> brave
    cfg = {"discovery": {"brave_api_key": "b"}}
    assert _select_websearch_backend(cfg) == "brave"
    # Oncelik sirasi: google > searxng > brave
    cfg = {
        "discovery": {
            "google_api_key": "k",
            "google_cx": "c",
            "searxng_url": "http://x",
            "brave_api_key": "b",
        }
    }
    assert _select_websearch_backend(cfg) == "google"


def test_backend_explicit_and_off():
    assert _select_websearch_backend({"discovery": {"websearch_backend": "off"}}) == "off"
    assert (
        _select_websearch_backend({"discovery": {"websearch_backend": "GOOGLE"}})
        == "google"
    )
    assert (
        _select_websearch_backend({"discovery": {"websearch_backend": "disabled"}})
        == "off"
    )


def test_parse_ddg_html_extracts_urls():
    html = """
    <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fd%C3%B6ner&amp;rut=abc">Sonuç 1</a>
    <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fkomagene.com.tr%2Fmenu&amp;rut=def">Sonuç 2</a>
    <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fd%C3%B6ner&amp;rut=ghi">Sonuç 1 tekrar</a>
    <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fduckduckgo.com%2Freklam&amp;rut=jkl">Reklam</a>
    """
    urls = _parse_ddg_html(html)
    assert "https://example.com/döner" in urls
    assert "https://komagene.com.tr/menu" in urls
    assert "https://duckduckgo.com/reklam" not in urls
    assert len(urls) == 2  # dedupe: ayni URL bir kez


def test_parse_ddg_html_new_direct_format():
    """Yeni DDG formati: sonuclar dogrudan href olarak gelir (uddg yok)."""
    html = """
    <a rel="nofollow" class="result__a" href="https://tr.wikipedia.org/wiki/Yapay_zek%C3%A2">Yapay zekâ - Vikipedi</a>
    <a rel="nofollow" class="result__a" href="https://www.oracle.com/tr/artificial-intelligence/what-is-ai/">Oracle</a>
    <a rel="nofollow" class="result__a" href="//duckduckgo.com/help">Yardim</a>
    """
    urls = _parse_ddg_html(html)
    assert "https://tr.wikipedia.org/wiki/Yapay_zek%C3%A2" in urls
    assert "https://www.oracle.com/tr/artificial-intelligence/what-is-ai/" in urls
    # DDG ic sayfalari elenmeli
    assert all("duckduckgo.com" not in u for u in urls)
    assert len(urls) == 2


def test_parse_ddg_html_empty():
    assert _parse_ddg_html("") == []
    assert _parse_ddg_html("<html><body>sonuc yok</body></html>") == []


def test_websearch_query_building():
    interpretation = {"city": "Samsun", "scope": "LOCAL"}
    strategy = {
        "target_terms": ["doner", "donerci", "restoran", "kebap", "izgara", "fazla"]
    }
    q = _websearch_query(interpretation, strategy)
    # ilk 4 terim + sehir; fazlalik atildi
    assert q == "doner donerci restoran kebap Samsun"

    # Yerel olmayan sorguda sehir yok
    q2 = _websearch_query({"city": None, "scope": "TOPICAL"}, {"target_terms": ["kahve"]})
    assert q2 == "kahve"

    # Bos strateji -> bos sorgu
    assert _websearch_query({}, {"target_terms": []}) == ""


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-v"]))
