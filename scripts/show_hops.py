"""Siteden siteye sicrama kaniti: link kesfiyle bulunup INDEKSLENEN siteler."""

import sqlite3
import sys

sys.path.insert(0, ".")
db = sqlite3.connect("data/atilla.sqlite")
db.row_factory = sqlite3.Row

print("=== A) BASLANGIC SITELERI (tohumlar, source=osm) ===")
rows = db.execute(
    "SELECT url, domain, priority, geo_lat, geo_lon FROM frontier "
    "WHERE source = 'osm' ORDER BY priority DESC LIMIT 12"
).fetchall()
for r in rows:
    geo = f"  (koordinat: {r['geo_lat']:.3f},{r['geo_lon']:.3f})" if r["geo_lat"] else ""
    print(f"  {r['url']:<45} oncelik {r['priority']:.0f}{geo}")

print()
print("=== B) LINKE TAKIP EDILIP INDEKSLENEN SITELER ===")
print("    (hicbir tohum kaynaginda yoklardi; crawl sirasinda bulundular)")
rows = db.execute(
    """SELECT d.domain, d.title, d.url, d.relevance_score
       FROM docs d
       JOIN frontier f ON f.url = d.url
       WHERE f.source = 'link'
       ORDER BY d.relevance_score DESC"""
).fetchall()
for r in rows:
    print(f"  [{r['domain']:<28}] {r['title'][:50]}  (ilgi puani {r['relevance_score']:.0f})")

print()
print("=== C) KEşİF ZİNCİRİ DERİNLİĞİ (depth dagilimi) ===")
for r in db.execute(
    "SELECT depth, source, COUNT(*) AS n FROM frontier GROUP BY depth, source ORDER BY depth"
):
    print(f"  depth {r['depth']}: {r['source']:<12} {r['n']} URL")

print()
print("=== D) KUYRUGU BEKLEYEN KESFEDILMIS SITELER (henüz taranacak) ===")
rows = db.execute(
    """SELECT domain, COUNT(*) AS n, MAX(priority) AS p FROM frontier
       WHERE status = 'pending' GROUP BY domain
       ORDER BY p DESC LIMIT 10"""
).fetchall()
for r in rows:
    print(f"  {r['domain']:<32} {r['n']} URL sırada (max oncelik {r['p']:.0f})")
