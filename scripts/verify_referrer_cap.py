"""Referrer takibi + domain cap dogrulamasi (gercek internet crawl'i ile)."""

import json
import sys
import time
import urllib.parse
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


print("1) Crawl baslatiliyor (max_pages=60)...")
r = post(
    "/api/crawl/start",
    {"q": "Samsun'daki dönerciler", "advanced": {"max_pages": 60, "max_depth": 2}},
)
crawl_id = r["crawl_id"]
print("   crawl_id:", crawl_id)

for i in range(90):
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
            "   ... {} | crawled={} indexed={} pending={}".format(
                s["control"]["actual"],
                j.get("pages_crawled"),
                j.get("pages_indexed"),
                s["frontier"].get("pending"),
            )
        )
j = (get("/api/crawl/status").get("job") or {})
print(
    "2) Crawl bitti: status={} crawled={} indexed={}".format(
        j.get("status"), j.get("pages_crawled"), j.get("pages_indexed")
    )
)

# --- Referrer dogrulamasi ---
f = get("/admin/frontier?limit=30")
rec = f["recent_discovered"]
with_ref = [r for r in rec if r.get("referrer")]
link_src = [r for r in rec if r.get("source") == "link" and r.get("referrer")]
print(
    "3) Referrer: son {} kesiften {} tanesi referrer tasiyor".format(
        len(rec), len(with_ref)
    )
)
for r in with_ref[:4]:
    print("    ", r["url"][:60])
    print("      <- keşfedildiği sayfa:", (r["referrer"] or "")[:60])

# --- Kesif zinciri endpoint'i ---
if with_ref:
    target = with_ref[0]["url"]
    chain = get(
        "/admin/discovery-chain?url=" + urllib.parse.quote(target, safe="")
    )
    print("4) Kesif zinciri ({}): {} hop".format(target[:50], chain["hops"]))
    for step in chain["chain"]:
        print(
        "    [{}] {} <- {}".format(
            step.get("source", "?"), (step.get("url") or "")[:55],
                (step.get("referrer") or "TOHUM")[:45],
            )
        )

# --- Domain cap dogrulamasi ---
import sqlite3

db = sqlite3.connect("data/atilla.sqlite")
db.row_factory = sqlite3.Row
rows = db.execute(
    """SELECT domain, COUNT(*) AS n FROM frontier
       WHERE status = 'capped' GROUP BY domain ORDER BY n DESC LIMIT 5"""
).fetchall()
total_capped = db.execute(
    "SELECT COUNT(*) FROM frontier WHERE status = 'capped'"
).fetchone()[0]
print("5) Domain cap: toplam {} URL 'capped' durumunda".format(total_capped))
for r in rows:
    print("    ", r["domain"], "->", r["n"], "URL (limit dolunca kapatildi)")

dom = db.execute(
    """SELECT domain, COUNT(*) AS n FROM frontier
       WHERE crawl_id = ? AND status = 'done' GROUP BY domain
       ORDER BY n DESC LIMIT 5""",
    (crawl_id,),
).fetchall()
print("6) Bu crawl'da domain basina indekslenen sayfa (cap=50):")
for r in dom:
    print("    ", r["domain"], "->", r["n"], "sayfa")
db.close()

ok = len(with_ref) > 0
print()
print("SONUC:", "BASARILI" if ok else "REFERRER YOK - SORUN VAR")
