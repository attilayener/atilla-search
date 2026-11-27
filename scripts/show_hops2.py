import sqlite3
import sys

sys.path.insert(0, ".")
db = sqlite3.connect("data/atilla.sqlite")
db.row_factory = sqlite3.Row

print("=== C) KEşİF ZİNCİRİ DERİNLİĞİ ===")
for r in db.execute(
    "SELECT depth, source, COUNT(*) AS n FROM frontier GROUP BY depth, source ORDER BY depth, source"
):
    print(f"  depth {r['depth']}: {r['source']:<12} {r['n']} URL")

print()
print("=== D) SIRADA BEKLEYEN SITELER ===")
for r in db.execute(
    """SELECT domain, COUNT(*) AS n, MAX(priority) AS p FROM frontier
       WHERE status = 'pending' GROUP BY domain ORDER BY p DESC LIMIT 12"""
):
    print(f"  {r['domain']:<34} {r['n']:>3} URL (max oncelik {r['p']:.0f})")

print()
print("=== E) lahmacun.com.tr NEREDEN KESFEDILDI? (olay kaydi) ===")
for r in db.execute(
    """SELECT ts, url, data FROM events
       WHERE type = 'QUEUE_ADD' AND data LIKE '%lahmacun%'
       ORDER BY id LIMIT 3"""
):
    print(f"  {r['ts'][11:19]}  kaynak sayfa: {r['url']}")

print()
print("=== F) lahmacun HANGI SAYFADAN BULUNDU (index akisi) ===")
for r in db.execute(
    """SELECT ts, url, data FROM events
       WHERE type = 'CRAWL_SUCCESS' AND url LIKE '%lahmacun%'
       ORDER BY id LIMIT 3"""
):
    print(f"  {r['ts'][11:19]}  tarandi: {r['url'][:70]}")
