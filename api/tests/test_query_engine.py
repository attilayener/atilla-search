"""Query Engine testleri (spec 12-16 senaryolari)."""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent.parent))

from api.discovery import normalize_url  # noqa: E402
from api.query_engine import RuleBasedQueryEngine, extract_location, fold  # noqa: E402

QE = RuleBasedQueryEngine()


def test_fold_turkish():
    assert fold("SAMSUN") == "samsun"
    assert fold("İstanbul") == "istanbul"
    assert fold("ISTANBUL") == "istanbul"
    assert fold("dönerci") == "donerci"
    assert fold("Çarşamba") == "carsamba"


class TestQueryInterpretation:
    def test_samsun_donerciler(self):
        """Spec 12: Samsun'daki dönerciler."""
        r = QE.interpret("Samsun'daki dönerciler")
        i = r["interpreted"]
        assert i["city"] == "Samsun"
        assert i["country"] == "Türkiye"
        assert i["scope"] == "LOCAL"
        assert i["intent"] == "local_business_search"
        assert i["language"] == "tr"
        assert "döner" in " ".join(i["topic"]) or "doner" in " ".join(fold(t) for t in i["topic"])
        # strateji genisletilmis terimler icermeli (spec 18)
        s = r["strategy"]
        assert "restoran" in s["target_terms"] or "kebap" in s["target_terms"]
        assert "samsun" in s["location_terms"]
        assert s["scope"] == "LOCAL"

    def test_hamburg_hamburger(self):
        """Spec 13 ornek 1: Hamburg'daki hamburger restoranları."""
        r = QE.interpret("Hamburg'daki hamburger restoranları")
        i = r["interpreted"]
        assert i["city"] == "Hamburg"
        assert i["country"] == "Almanya"
        assert i["language"] == "de"
        assert i["scope"] == "LOCAL"

    def test_samsun_fotograf_kisisel(self):
        """Spec 13 ornek 2: Samsun'da doğa fotoğrafçılığı yapan kişisel siteler.
        Site-turu aramalari fiziksel konum gerektirmez -> TOPICAL (spec 19)."""
        r = QE.interpret("Samsun'da doğa fotoğrafçılığı yapan kişisel siteler")
        i = r["interpreted"]
        assert i["city"] == "Samsun"
        assert i["scope"] == "TOPICAL"
        assert any(t in i["site_type"] for t in ("personal", "portfolio", "blog"))
        # stratejide samsun konum terimi yine de gcl sinyal olarak bulunmali
        assert "samsun" in r["strategy"]["location_terms"]

    def test_python_websocket_tutorial(self):
        """Spec 13 ornek 3: Python websocket tutorial."""
        r = QE.interpret("Python websocket tutorial")
        i = r["interpreted"]
        assert i["country"] is None
        assert i["city"] is None
        assert i["scope"] == "GLOBAL"
        assert i["intent"] == "informational_search"
        assert "python" in i["topic"] and "websocket" in i["topic"]

    def test_ambiguous_burger(self):
        """Spec 16: belirsiz sorgu -> tek soru."""
        r = QE.interpret("burger")
        i = r["interpreted"]
        assert i["clarification"] is not None
        assert "Nerede" in i["clarification"]

    def test_explicit_location_no_clarification(self):
        """Hamburg'daki hamburgerciler -> tekrar soru sorulmaz."""
        r = QE.interpret("Hamburg'daki hamburgerciler")
        assert r["interpreted"]["clarification"] is None

    def test_district_extraction(self):
        """Ilce adi da konum olarak cikarilmali (spec 20)."""
        loc = extract_location("Atakum'daki dönerciler")
        assert loc is not None
        assert loc["city"] == "Samsun"
        assert loc["matched"] == "Atakum"

    def test_district_full_list_samsun(self):
        """Samsun'un tum ilceleri taninmali (spec 20)."""
        for district in [
            "Atakum", "İlkadım", "Canik", "Tekkeköy", "Bafra", "Çarşamba",
            "Terme", "Vezirköprü", "Alaçam", "19 Mayıs", "Havza", "Ladik",
            "Kavak", "Salıpazarı", "Ayvacık", "Asarcık", "Yakakent",
        ]:
            loc = extract_location(f"{district} döner")
            assert loc is not None, f"{district} taninmadi"
            assert loc["city"] == "Samsun"


class TestAdvancedSettings:
    def test_advanced_overrides(self):
        r = QE.interpret(
            "döner",
            advanced={
                "city": "Samsun",
                "scope": "LOCAL",
                "max_pages": 100,
                "max_depth": 2,
                "tld": [".tr"],
                "site_type": ["business"],
                "language": "tr",
            },
        )
        s = r["strategy"]
        assert s["max_pages"] == 100
        assert s["max_depth"] == 2
        assert s["tld_filter"] == [".tr"]


class TestUrlNormalization:
    def test_tracking_params(self):
        assert normalize_url("https://example.com/page?utm_source=x&id=2") == "https://example.com/page?id=2"

    def test_www_and_slash(self):
        assert normalize_url("http://www.example.com/page/") == "http://example.com/page"

    def test_blocked_extension(self):
        assert normalize_url("https://example.com/photo.jpg") is None
        assert normalize_url("https://example.com/file.pdf?x=1") is None
        assert normalize_url("https://example.com/video.mp4") is None

    def test_scheme_add(self):
        assert normalize_url("example.com").startswith("https://")


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-v"]))
