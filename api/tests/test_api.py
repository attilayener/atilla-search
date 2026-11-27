"""FastAPI endpoint testleri (daemon bagimliligi olmayan kismi)."""

from __future__ import annotations

import sys
from pathlib import Path

import pytest
from fastapi.testclient import TestClient

sys.path.insert(0, str(Path(__file__).resolve().parent.parent.parent))

from api.main import app  # noqa: E402

client = TestClient(app)


def test_health():
    r = client.get("/health")
    assert r.status_code == 200
    body = r.json()
    assert body["status"] == "ok"
    assert body["service"] == "atilla-api"


def test_interpret_endpoint():
    r = client.post("/api/query/interpret", json={"q": "Samsun'daki dönerciler"})
    assert r.status_code == 200
    body = r.json()
    i = body["interpreted_query"]
    assert i["city"] == "Samsun"
    assert i["scope"] == "LOCAL"
    assert body["strategy"]["scope"] == "LOCAL"
    assert "samsun" in body["strategy"]["location_terms"]


def test_search_daemon_down_returns_503():
    """Daemon calismiyorsa arama 503 ile net hata vermeli (sahte sonuc yok)."""
    r = client.get("/search", params={"q": "samsun döner"})
    # daemon yok -> 503; varsa -> 200 (test ortaminda ikisi de kabul)
    assert r.status_code in (200, 503)
    body = r.json()
    assert body["interpreted_query"]["city"] == "Samsun"
    if r.status_code == 503:
        assert "daemon" in body["error"].lower() or "calismiyor" in body["error"].lower()
        assert body["results"] == []


def test_crawl_start_and_control():
    """Baslat -> durum -> duraklat -> devam -> durdur akisi (kontrol tablosu uzerinden)."""
    r = client.post(
        "/api/crawl/start",
        json={"q": "Samsun'daki dönerciler", "advanced": {"max_pages": 5}},
    )
    assert r.status_code == 200
    body = r.json()
    assert body["ok"] is True
    crawl_id = body["crawl_id"]
    assert crawl_id.startswith("crawl_")

    s = client.get("/api/crawl/status").json()
    assert s["control"]["desired"] in ("RUN", "IDLE")

    p = client.post("/api/crawl/pause").json()
    assert p["ok"] is True
    assert client.get("/api/crawl/status").json()["control"]["desired"] == "PAUSE"

    res = client.post("/api/crawl/resume").json()
    assert res["ok"] is True
    assert client.get("/api/crawl/status").json()["control"]["desired"] == "RUN"

    st = client.post("/api/crawl/stop").json()
    assert st["ok"] is True
    assert client.get("/api/crawl/status").json()["control"]["desired"] == "STOP"


def test_admin_endpoints():
    for path in [
        "/stats",
        "/admin/frontier",
        "/admin/index",
        "/admin/disk",
        "/admin/domains",
        "/admin/history",
        "/admin/rejected",
    ]:
        r = client.get(path)
        assert r.status_code == 200, f"{path} -> {r.status_code}"
    disk = client.get("/admin/disk").json()
    # Ham HTML ve medya dosyalari asla diskte olmamali (spec 79)
    assert disk["disk"]["raw_html_bytes"] == 0
    assert disk["disk"]["images_bytes"] == 0
    assert disk["disk"]["video_bytes"] == 0
    assert disk["disk"]["pdf_bytes"] == 0


def test_discovery_chain_endpoint():
    """Referrer zinciri geriye yurunmeli: tohum -> sayfa -> alt sayfa."""
    import time

    from api import db as dbm
    from api.main import DB_PATH

    conn = dbm.connect(DB_PATH)
    crawl_id = "crawl_test_chain"
    now = int(time.time())
    seed_url = "https://chain-test.example.com/"
    mid_url = "https://chain-test.example.com/orta"
    end_url = "https://chain-test.example.com/son"
    try:
        conn.executemany(
            """INSERT OR IGNORE INTO frontier
               (url, domain, priority, depth, status, first_seen, crawl_id,
                source, referrer)
               VALUES (?, ?, 50, ?, 'pending', ?, ?, ?, ?)""",
            [
                (seed_url, "chain-test.example.com", 0, now, crawl_id, "seed", None),
                (mid_url, "chain-test.example.com", 1, now, crawl_id, "link", seed_url),
                (end_url, "chain-test.example.com", 2, now, crawl_id, "link", mid_url),
            ],
        )
        conn.commit()

        r = client.get(
            "/admin/discovery-chain", params={"url": end_url, "max_hops": 10}
        )
        assert r.status_code == 200
        body = r.json()
        urls = [step["url"] for step in body["chain"]]
        # Zincir tohumdan sona dogru sirali ve tam olmali
        assert urls == [seed_url, mid_url, end_url]
        assert body["hops"] == 2
        assert body["chain"][0]["referrer"] is None  # tohum
        assert body["chain"][1]["referrer"] == seed_url
        assert body["chain"][2]["referrer"] == mid_url

        # Bilinmeyen URL: bos/hata zinciri degil, bilgi notu ile donmeli
        r2 = client.get(
            "/admin/discovery-chain",
            params={"url": "https://yok.example.com/x"},
        )
        assert r2.status_code == 200
        assert r2.json()["chain"][0].get("note") == "frontier'da bulunamadi"
    finally:
        conn.execute("DELETE FROM frontier WHERE url IN (?, ?, ?)", (seed_url, mid_url, end_url))
        conn.execute("DELETE FROM crawl_jobs WHERE crawl_id = ?", (crawl_id,))
        conn.commit()
        conn.close()


def test_events_endpoint():
    r = client.get("/api/events", params={"since": 0, "limit": 10})
    assert r.status_code == 200
    assert "events" in r.json()


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-v"]))
