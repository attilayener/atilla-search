# Mimari Notlar

## Süreç modeli

Üç süreç, tek SQLite (WAL) entegrasyon omurgası:

```
Next.js :3000 ──HTTP──▶ FastAPI :8000 ──HTTP──▶ Rust daemon :8900
                           │                         │
                           └───── SQLite (WAL) ──────┘
                            frontier / events / control / jobs / stats
```

- **Rust daemon** Tantivy index'ine sahip tek yazıcıdır. `serve` açılırken
  `control` tablosu sıfırlanır (eski oturum kalıntıları yeni süreci
  etkilemez). HTTP sunucusu yalnızca Ctrl+C ile kapanır; crawl STOP/PAUSE
  daemon'u durdurmaz.
- **FastAPI** sorgu yorumlar, discovery çalıştırır (arka plan görevi),
  aramayı daemon'a proxy'ler, SSE üretir (olayları SQLite'tan okur).
- **Next.js** tarayıcıdan doğrudan FastAPI'ye bağlanır (CORS açık).

## Kontrol durum makinesi

```
desired (Python/CLI yazar):  IDLE | RUN | PAUSE | STOP
actual  (daemon yazar):      IDLE | STARTING | CRAWLING | PAUSED |
                             STOPPING | STOPPED | COMPLETED | ERROR
```

- Supervisor (daemon içinde) 300 ms'de bir `desired` okur:
  `RUN` + canlı motor yok → pending/interrupted işi seç, motoru başlat
- Motor kendi döngüsünde `desired` okur: `PAUSE` → boşalt+commit+`PAUSED`;
  `STOP` → boşalt+commit+işi `stopped` yap; `max_pages`/frontier bitişi →
  `completed`
- `in_flight` sayacı spawn'dan ÖNCE artırılır (race önlemi)

## Veri modeli (SQLite)

- `frontier(id, url UNIQUE, domain, priority, depth, status, first_seen,
  last_crawled, next_crawl, retry_count, content_hash, crawl_id, source,
  geo_lat, geo_lon, error, http_status, content_type, referrer)` —
  `referrer`: bu URL'in hangi sayfadan keşfedildiği (tohumlarda NULL);
  `status` değerlerinden `capped`: domain sayfa limiti dolduğundan taranmadı
- `docs(id, url UNIQUE, canonical_url, domain, title, description, snippet,
  language, site_type, country, region, city, crawl_date, last_modified,
  content_hash UNIQUE, http_status, content_type, crawl_depth,
  relevance_score, crawl_id)` — yalnızca küçük metadata
- `url_doc(url, doc_id)` — aynı içeriğin alternatif URL'leri
- `events(id, ts, type, url, domain, data)` — halka tamponu (5000 cap)
- `control(id=1, desired, actual, updated_at)`
- `crawl_jobs(crawl_id PK, query, interpreted, strategy, status, max_pages,
  started_at, ended_at, pages_crawled, pages_indexed, discovered_urls)`
- `stats(key, value)` — canlı istatistikler (`live_stats`, `discovery_active`)
- `domains(domain, pages, last_crawl)`

Aynı DDL Rust (`src/db.rs`) ve Python (`api/db.py`) tarafında yansıtılır;
`CREATE TABLE IF NOT EXISTS` ile idempotent. Şema değişiklikleri her iki
taraftaki `migrate()` fonksiyonuyla eski DB'lere `ALTER TABLE` ile uygulanır
(ör. `referrer` kolonu) — kullanıcının verisi kaybolmaz.

## Keşif zinciri (referrer) ve domain cap

- Link keşfinde her yeni URL, kaynak sayfayı `referrer` olarak frontier'a
  yazar. `/admin/discovery-chain?url=...` endpoint'i referrer'ları geriye
  yürüyerek tohuma kadar olan zinciri döndürür (döngü koruması ve
  `max_hops` sınırıyla). Dashboard'da SON KEŞFEDİLENLER paneli her satırda
  "← referrer" gösterir.
- `max_pages_per_domain` (öntanımlı 50, `0` = sınırsız): worker bir URL'i
  işlemeye başlamadan önce o domain'in bu crawl'daki sayacına bakar; limit
  dolmuşsa URL `capped` yapılır ve aynı domain'in tüm pending URL'leri
  topluca kapatılır (`cap_domain`). Bu, tek başına 38+ sayfalık büyük bir
  kurumsal sitenin crawl bütçesini yemesini engeller; arama zamanındaki
  domain çeşitliliği politikasıyla (ilk sayfada aynı domain max 2) tamamlar.


## Tantivy şeması

| Alan | Tip | Indexed | Stored | Not |
|---|---|---|---|---|
| url | raw | ✓ | ✓ | delete_term + sonuç URL'si |
| url_text | fold | ✓ | – | URL eşleşme boost'u |
| title | fold | ✓ | ✓ | boost 4.0 |
| h1 | fold | ✓ | – | boost 3.0 |
| description | fold | ✓ | – | boost 2.0 |
| body | fold | ✓ | **–** | INDEXED/STORED=false (temel prensip) |
| snippet | – | – | ✓ | crawl anında üretilir (~400 karakter) |
| domain/lang/site_type/country/region/city | raw | ✓ | ✓ | filtreler |
| doc_id/relevance/crawl_date | sayı | ✓/– | ✓ | |

Önemli: tantivy 0.27'de `STRING` ve `TEXT` sabitleri `stored: false`;
saklanacak alanlarda açıkça `.set_stored()` çağrılır.

## Charset çözümleme

`parser::decode_html`: (1) Content-Type charset → (2) HTML meta charset
(ilk 2 KB) → (3) UTF-8 varsayılan. `encoding_rs` ile windows-1254 /
ISO-8859-9 doğru çözülür; hatalı decode'da sonraki adıma düşülür.

## Frontier önceliği

`compute_priority = 10 + 8×(terim URL'de) + 4×(terim domainde)
+ konum sinyalleri + bağlam (anchor) + kaynak bonusu (OSM +15, geo +8,
sitemap +5, CC +3) + site-türü ipuçları − 2×derinlik`, [0,100] aralığına
kırpılır. LOCAL kapsamda çapraz-domain linkler `min_link_priority`
(öntanımlı 20) altındaysa elenir; aynı domain alt sayfaları muaf tutulur.
