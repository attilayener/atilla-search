"""Web arama tohum kaynagi dogrulamasi (DuckDuckGo backend, gercek internet)."""

import json
import sys
import time
import urllib.request

sys.path.insert(0, ".")

API = "http://127.0.0.1:8000"


def post(path, body):
    data = json.dumps(body, ensure_ascii=False).encode("utf-8")
    req = urllib.request.Request(
        f"{API}{path}",
        data=data,
        headers={"Content-Type": "application/json; charset=utf-8"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=30) as r:
        return json.loads(r.read().decode("utf-8"))


def get(path, timeout=30):
    with urllib.request.urlopen(f"{API}{path}", timeout=timeout) as r:
        return json.loads(r.read().decode("utf-8"))


# Samsun DISI, tamamen konusal bir arama
query = "yapay zeka nedir"
print(f"1) Konusal crawl baslatiliyor: '{query}' (Samsun disi, TOPICAL kapsam)")
r = post(
    "/api/crawl/start",
    {"q": query, "advanced": {"max_pages": 40, "max_depth": 1}},
)
crawl_id = r["crawl_id"]
print("   crawl_id:", crawl_id)

for i in range(60):
    time.sleep(5)
    s = get("/api/crawl/status")
    j = s.get("job") or {}
    if j.get("status") in ("completed", "stopped") and s["control"]["actual"] in (
        "COMPLETED",
        "STOPPED",
        "IDLE",
    ):
        break
    if i % 4 == 0:
        print(
            "   ... {} | crawled={} indexed={}".format(
                s["control"]["actual"], j.get("pages_crawled"), j.get("pages_indexed")
            )
        )
j = get("/api/crawl/status").get("job") or {}
print(
    "2) Bitti: status={} crawled={} indexed={}".format(
        j.get("status"), j.get("pages_crawled"), j.get("pages_indexed")
    )
)

import sqlite3

db = sqlite3.connect("data/atilla.sqlite")
db.row_factory = sqlite3.Row
print()
print("3) WEB ARAMA TOHUMLARI (source='websearch'):")
rows = db.execute(
    "SELECT url, domain, priority, status FROM frontier "
    "WHERE crawl_id = ? AND source = 'websearch' ORDER BY priority DESC LIMIT 12",
    (crawl_id,),
).fetchall()
for r in rows:
    print("    [{:<9}] {}".format(r["status"], r["url"][:70]))
if not rows:
    print("    (hic websearch tohumu yok - backend loglarini kontrol et)")

print()
print("4) Bu crawl'da indekslenen sayfalar:")
for r in db.execute(
    "SELECT domain, COUNT(*) AS n FROM docs WHERE crawl_id = ? GROUP BY domain ORDER BY n DESC LIMIT 8",
    (crawl_id,),
):
    print("    ", r["domain"], "->", r["n"], "sayfa")
db.close()
