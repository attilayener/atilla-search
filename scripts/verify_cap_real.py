"""Domain cap'in gercek veride tetiklendigini kanitla (max_pages=200)."""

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


print("1) Buyuk crawl baslatiliyor (max_pages=200)...")
r = post(
    "/api/crawl/start",
    {"q": "Samsun'daki dönerciler", "advanced": {"max_pages": 200, "max_depth": 2}},
)
crawl_id = r["crawl_id"]
print("   crawl_id:", crawl_id)

for i in range(120):
    time.sleep(5)
    s = get("/api/crawl/status")
    j = s.get("job") or {}
    if j.get("status") in ("completed", "stopped") and s["control"]["actual"] in (
        "COMPLETED",
        "STOPPED",
        "IDLE",
    ):
        break
    if i % 6 == 0:
        print(
            "   ... crawled={} indexed={} pending={} capped={}".format(
                j.get("pages_crawled"),
                j.get("pages_indexed"),
                s["frontier"].get("pending"),
                s["frontier"].get("capped"),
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
print("3) Domain cap kaniti:")
for r in db.execute(
    """SELECT domain, COUNT(*) AS n FROM frontier
       WHERE crawl_id = ? AND status = 'capped' GROUP BY domain
       ORDER BY n DESC LIMIT 6""",
    (crawl_id,),
):
    print("    CAP'LENEN:", r["domain"], "->", r["n"], "URL (limit 50 dolunca)")
print("4) Domain basina indekslenenler:")
for r in db.execute(
    """SELECT domain, COUNT(*) AS n FROM frontier
       WHERE crawl_id = ? AND status = 'done' GROUP BY domain
       ORDER BY n DESC LIMIT 6""",
    (crawl_id,),
):
    print("    ", r["domain"], "->", r["n"], "sayfa")
db.close()
