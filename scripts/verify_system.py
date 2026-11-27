"""Son dogrulama: URL alanlari, Turkce metin ve 'STOP daemon'u oldurmuyor'."""

import json
import sys
import time
import urllib.request

sys.path.insert(0, ".")


def post(path, body):
    data = json.dumps(body, ensure_ascii=False).encode("utf-8")
    req = urllib.request.Request(
        f"http://127.0.0.1:8000{path}",
        data=data,
        headers={"Content-Type": "application/json; charset=utf-8"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=30) as r:
        return json.loads(r.read().decode("utf-8"))


def get(path, timeout=20):
    with urllib.request.urlopen(f"http://127.0.0.1:8000{path}", timeout=timeout) as r:
        return json.loads(r.read().decode("utf-8"))


def daemon_alive():
    try:
        with urllib.request.urlopen("http://127.0.0.1:8900/health", timeout=5) as r:
            return json.loads(r.read())["status"] == "ok"
    except Exception:
        return False


print("1) Daemon canli mi:", daemon_alive())

# 2) Yeni crawl baslat (Samsun dnerciler)
r = post(
    "/api/crawl/start",
    {"q": "Samsun'daki dönerciler", "advanced": {"max_pages": 12, "max_depth": 1}},
)
print("2) Crawl basladi:", r["crawl_id"])

for i in range(40):
    time.sleep(5)
    s = get("/api/crawl/status")
    j = s.get("job") or {}
    if j.get("status") in ("completed", "stopped") and s["control"]["actual"] in (
        "COMPLETED",
        "STOPPED",
        "IDLE",
    ):
        print(
            "3) Crawl bitti: crawled={} indexed={} discovered={}".format(
                j.get("pages_crawled"), j.get("pages_indexed"), j.get("discovered_urls")
            )
        )
        break
    if i % 4 == 0:
        print(
            "   ... {} / {} | p={}".format(
                s["control"]["actual"],
                (j.get("pages_crawled"), j.get("pages_indexed")),
                s["frontier"].get("pending"),
            )
        )

# 3) Arama sonuclarinda URL ve Turkce kontrolu
res = get("/search?q=" + urllib.request.quote("samsun döner"))
print("4) Arama:", res.get("total"), "sonuc")
ok_url = 0
ok_tr = 0
for item in res.get("results", []):
    if item.get("url", "").startswith("http"):
        ok_url += 1
    if item.get("title") and "\ufffd" not in item["title"]:
        ok_tr += 1
    print("   -", (item.get("title") or "")[:60], "|", item.get("url", "")[:60])
print(
    "5) URL dolu: {}/{} | Turkce bozulmamis: {}/{}".format(
        ok_url, len(res.get("results", [])), ok_tr, len(res.get("results", []))
    )
)

# 4) STOP daemon'u oldurmuyor mu? (ana bug senaryosu)
print("6) Ikinci crawl baslatiliyor (STOP testi)...")
post("/api/crawl/start", {"q": "Samsun'daki dönerciler", "advanced": {"max_pages": 50}})
time.sleep(8)
print("   STOP gonderiliyor...")
post("/api/crawl/stop", {})
for i in range(20):
    time.sleep(2)
    s = get("/api/crawl/status")
    if s["control"]["actual"] in ("STOPPED", "COMPLETED", "IDLE"):
        break
print("7) Crawl durdu, durum:", get("/api/crawl/status")["control"])
time.sleep(3)
alive = daemon_alive()
print("8) STOP sonrasi daemon HAYATTA mi:", alive)

# 5) GET /search (curl kabul kriteri)
with urllib.request.urlopen(
    "http://127.0.0.1:8900/search?q=samsun&page_size=2", timeout=10
) as r2:
    d = json.loads(r2.read().decode("utf-8"))
print("9) GET /search?q=samsun ->", d.get("total"), "sonuc, ilk url:", (d.get("results") or [{}])[0].get("url", "")[:60])

basari = alive and ok_url > 0 and ok_tr > 0
print()
print("SONUC:", "BASARILI" if basari else "SORUN VAR")
