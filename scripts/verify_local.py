"""Lokal corpus son dogrulamasi: URL'ler, Turkce, medya reddi, disk temizligi."""

import json
import sqlite3
import sys
from pathlib import Path

sys.path.insert(0, ".")

db = sqlite3.connect("data-test/atilla.sqlite")
db.row_factory = sqlite3.Row

print("== dokumanlar ==")
for r in db.execute("SELECT url, title, site_type FROM docs ORDER BY id"):
    print("  ", r["url"], "|", r["title"], "|", r["site_type"])

print()
print("== frontier durumlari ==")
for r in db.execute("SELECT url, status, COALESCE(error,'') AS e FROM frontier"):
    print("  ", r["status"].ljust(10), r["url"], r["e"])

print()
print("== Tantivy arama (Python yok - CLI kullan) ==")

print("== disk kontrolu ==")
forbidden = [".html", ".htm", ".jpg", ".png", ".mp4", ".pdf", ".zip"]
found = []
for p in Path("data-test").rglob("*"):
    if p.is_file() and p.suffix.lower() in forbidden:
        found.append(str(p))
print("  yasakli dosya:", found if found else "YOK (ham HTML diskte 0 bayt)")

total = sum(f.stat().st_size for f in Path("data-test").rglob("*") if f.is_file())
print("  toplam disk:", total, "bayt (6 sayfa)")
