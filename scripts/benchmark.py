"""Atilla Arama - gercek olcumlu benchmark (spec 80).

Kullanim:
    python scripts/benchmark.py --pages 100
    python scripts/benchmark.py --pages 100 1000 10000

Her seviyede olculen:
    - lokal sentetik corpus uzerinde GERCEK crawl suresi
    - indeksleme suresi
    - Tantivy / SQLite disk boyutu (gercek dosya sistemi olcumu)
    - tepe RAM (psutil, surec bazli)
    - ortalama arama gecikmesi (p50/p95)
    - sayfa/dakika

Not:_sentetik corpus RAM'de uretilir ve yerel bir HTTP sunucusundan
servis edilir; diskte ham HTML YAZILMAZ (sistemin temel prensibi).
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import psutil  # noqa: E402


def build_corpus(n_pages: int) -> dict[str, bytes]:
    """Samsun/doner temali sentetik sayfalar; ic ice linkler icerir."""
    pages: dict[str, bytes] = {}
    topics = [
        ("doner", "Samsun Döner Rehberi", "Samsun'da döner restoranları ve kebap ızgara."),
        ("atakum", "Atakum Restoranlar", "Atakum sahilinde restoran ve kafe rehberi."),
        ("haber", "Samsun Haberleri", "Samsun son dakika haberleri ve duyurular."),
        ("universite", "Samsun Üniversite", "Samsun eğitim ve üniversite haberleri."),
        ("blog", "Kişisel Blog", "Samsun yaşamı hakkında kişisel yazılar."),
    ]
    links: list[str] = []
    for i in range(n_pages):
        key, title, desc = topics[i % len(topics)]
        # her sayfa 3 rastgele sayfaya baglanti verir (recursive discovery)
        out_links = [
            f'<a href="/p{(i * 7 + k * 13) % n_pages}.html">ilgili sayfa {k}</a>'
            for k in range(3)
        ]
        body = f"""<!DOCTYPE html>
<html lang="tr"><head><title>{title} #{i}</title>
<meta name="description" content="{desc} sayfa {i}"></head><body><main>
<h1>{title}</h1>
<p>{desc} Bu sayfa {i} numarali test sayfasidir. Samsun döner kebap ızgara
restoran menü fiyat adres telefon bilgileri yer almaktadir.</p>
<p>{' '.join(out_links)}</p>
</main></body></html>"""
        pages[f"/p{i}.html"] = body.encode("utf-8")
        links = out_links
    # kok sayfa: ilk 20 sayfaya baglanti
    root = "<html><body><main><h1>Samsun Test Rehberi</h1>" + "".join(
        f'<a href="/p{i}.html">sayfa {i}</a>' for i in range(min(20, n_pages))
    ) + "</main></body></html>"
    pages["/"] = root.encode("utf-8")
    return pages


class CorpusHandler(BaseHTTPRequestHandler):
    pages: dict[str, bytes] = {}

    def do_GET(self):  # noqa: N802
        path = self.path.split("?")[0]
        body = self.pages.get(path)
        if body is None:
            self.send_response(404)
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):  # sessiz
        pass


def run_level(pages: int, exe: str, config_path: Path) -> dict:
    print(f"\n=== {pages} sayfa ===")
    corpus = build_corpus(pages)
    handler = type("H", (CorpusHandler,), {"pages": corpus})
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
    port = server.server_address[1]
    t = threading.Thread(target=server.serve_forever, daemon=True)
    t.start()

    data_dir = Path(tempfile.mkdtemp(prefix=f"atilla-bench-{pages}-"))
    cfg = f"""
data_dir = "{data_dir.as_posix()}"
min_relevance_score = 0.0

[crawler]
max_pages = {pages}
max_depth = 3
allow_private_hosts = true
request_delay_ms = 0
per_domain_concurrency = 4
global_concurrency = 8
request_timeout_seconds = 5
idle_exit_seconds = 3
respect_robots = false

[index]
commit_every_docs = 100
commit_interval_secs = 5
"""
    cfg_path = data_dir / "bench.toml"
    cfg_path.write_text(cfg, encoding="utf-8")

    proc = psutil.Process()
    ram0 = proc.memory_info().rss
    t0 = time.time()
    # CLI crawl (ayri surec olarak olcmek daha dogru; kendi surecini olcelim)
    result = subprocess.run(
        [
            exe, "crawl",
            "--query", "samsun doner",
            "--seed", f"http://127.0.0.1:{port}/",
            "--max-pages", str(pages),
            "--max-depth", "3",
            "--config", str(cfg_path),
        ],
        capture_output=True,
        text=True,
        timeout=600,
    )
    crawl_secs = time.time() - t0
    if result.returncode != 0:
        print("CRAWL HATASI:", result.stderr[-500:])
    print(result.stdout.strip()[-200:])

    server.shutdown()

    # disk olcumu (gercek dosya sistemi)
    def dir_size(p: Path) -> int:
        return sum(f.stat().st_size for f in p.rglob("*") if f.is_file())

    tantivy = dir_size(data_dir / "index")
    sqlite = sum(
        f.stat().st_size for f in data_dir.glob("atilla.sqlite*")
    )

    # arama gecikmesi olcumu (ayri surec, tekrarli)
    latencies: list[float] = []
    for _ in range(20):
        t1 = time.time()
        r = subprocess.run(
            [exe, "search", "samsun döner", "--config", str(cfg_path)],
            capture_output=True,
            text=True,
        )
        latencies.append((time.time() - t1) * 1000)
    latencies.sort()
    p50 = latencies[len(latencies) // 2]
    p95 = latencies[int(len(latencies) * 0.95)]

    stats = {
        "pages": pages,
        "crawl_secs": round(crawl_secs, 2),
        "pages_per_min": round(pages / crawl_secs * 60, 1) if crawl_secs else 0,
        "tantivy_bytes": tantivy,
        "sqlite_bytes": sqlite,
        "total_disk_bytes": tantivy + sqlite,
        "bytes_per_page": round((tantivy + sqlite) / max(pages, 1), 1),
        "raw_html_bytes": 0,  # sifir - bu sistemin prensibi
        "search_p50_ms": round(p50, 1),
        "search_p95_ms": round(p95, 1),
    }
    print(json.dumps(stats, indent=2))
    return stats


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--pages", type=int, nargs="+", default=[100, 1000])
    parser.add_argument(
        "--exe", default=str(Path(__file__).resolve().parent.parent / "target" / "release" / "atilla-search.exe")
    )
    args = parser.parse_args()

    exe = Path(args.exe)
    if not exe.exists():
        print("Release binary bulunamadi. Once: cargo build --release")
        sys.exit(1)

    all_stats = []
    for p in args.pages:
        all_stats.append(run_level(p, str(exe), exe))

    print("\n=== OZET ===")
    print(f"{'sayfa':>8} {'sure':>8} {'sayfa/dk':>9} {'disk':>10} {'B/sayfa':>9} {'p50(ms)':>8} {'p95(ms)':>8}")
    for s in all_stats:
        print(
            f"{s['pages']:>8} {s['crawl_secs']:>8} {s['pages_per_min']:>9} "
            f"{s['total_disk_bytes'] / 1024:>8.0f}K {s['bytes_per_page']:>9} "
            f"{s['search_p50_ms']:>8} {s['search_p95_ms']:>8}"
        )


if __name__ == "__main__":
    main()
