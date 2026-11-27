"""Kesif kanitlari: hangi site nasil bulundu, kac yeni site kesfedildi."""

import sqlite3
import sys

sys.path.insert(0, ".")
db = sqlite3.connect("data/atilla.sqlite")
db.row_factory = sqlite3.Row

print("=== 1) KEŞİF KAYNAĞINA GÖRE URL SAYILARI ===")
for r in db.execute(
    "SELECT source, COUNT(*) AS n, COUNT(DISTINCT domain) AS domain "
    "FROM frontier GROUP BY source ORDER BY n DESC"
):
    print(f"  {r['source']:<14} {r['n']:>5} URL  ({r['domain']} farkli domain)")

print()
print("=== 2) KEŞİF KAYNAĞINA GÖRE ÖRNEK DOMAİNLER ===")
for source in ["osm", "commoncrawl", "sitemap", "link", "seed"]:
    rows = db.execute(
        "SELECT DISTINCT domain FROM frontier WHERE source = ? LIMIT 6", (source,)
    ).fetchall()
    if rows:
        print(f"  {source:<12}: {', '.join(r['domain'] for r in rows)}")

print()
print("=== 3) LINK KEŞFİYLE BULUNAN YENİ SİTELER (cross-domain) ===")
rows = db.execute(
    """SELECT f.domain, f.url, f.status FROM frontier f
       WHERE f.source = 'link'
       AND f.domain NOT IN (SELECT DISTINCT domain FROM frontier WHERE source != 'link')
       GROUP BY f.domain LIMIT 12"""
).fetchall()
for r in rows:
    print(f"  {r['domain']:<32} {r['status']:<10} {r['url'][:60]}")

print()
print("=== 4) DEDUPE ETKİSİ (aynı URL tekrar keşfedildi mi?) ===")
r = db.execute("SELECT COUNT(*) AS n FROM frontier").fetchone()
total_push_attempts = db.execute(
    "SELECT SUM(discovered_urls) FROM crawl_jobs"
).fetchone()[0] or 0
print(f"  kuyruğa eklenmeye çalışan URL: {total_push_attempts}")
print(f"  benzersiz (dedupe sonrası):    {r['n']}")
print(f"  => {total_push_attempts - r['n']} tekrar elendi (INSERT OR IGNORE)")

print()
print("=== 5) ZİYARET EDİLEN SİTELER (domains tablosu) ===")
for r in db.execute(
    "SELECT domain, pages FROM domains ORDER BY pages DESC LIMIT 10"
):
    print(f"  {r['domain']:<32} {r['pages']} sayfa indekslendi")
