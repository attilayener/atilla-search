# ATİLLA ARAMA

Windows 11 üzerinde yerel olarak çalışan, gerçek bir **mini web arama motoru**.
UI demosu değil: crawler gerçekten web'den URL keşfeder, sayfaları ziyaret
eder, HTML içeriğini RAM'de işler, yeni bağlantılar keşfeder, sayfaları
sıkıştırılmış bir search index'e yazar; kullanıcı doğal dille sorgu yapar ve
sistem gerçek sonuçlar gösterir.

> **Temel felsefe:** Sayfayı gör → işle → indeksle → unut.
> Ham HTML arşivi YOKTUR. Raw HTML diskte **0 bayttır**.

```
                         ATILLA ARAMA
                              │
                              ▼
                    ┌───────────────────┐
                    │ Query Understanding│  (Python, kural tabanli)
                    └─────────┬─────────┘
                              ▼
                    Search / Crawl Strategy
                              │
             ┌────────────────┼────────────────┐
             ▼                ▼                ▼
          OSM/Overpass    Common Crawl      Sitemap/Link
             │                │                │
             └────────────────┼────────────────┘
                              ▼
                       URL DISCOVERY
                              ▼
                       URL FRONTIER (SQLite)
                              ▼
                    CRAWLER (Rust, tokio)
                       │            │
              HTML FETCH        LINK EXTRACTION
                       │            │
              CONTENT-TYPE/         │
              SIZE/SSRF FILTRESI    │
                       ▼            │
                 CONTENT PARSER     │
                       ▼            │
                 RELEVANCE ENGINE   │
                       ▼            ▼
                 SEARCH INDEX (Tantivy, body INDEXED/STORED=false)
                              │
                              ▼
                     FastAPI (port 8000)
                              ▼
                    Next.js UI (port 3000)
```

## Özellikler

- **Doğal dil sorgusu**: "Samsun'daki dönerciler" → intent/konu/şehir/site-türü/dil otomatik çıkarımı
- **Otomatik başlangıç URL keşfi**: web arama motoru tohumları (DuckDuckGo / Google CSE / SearXNG / Brave — pluggable), OSM Overpass (işletme siteleri), Common Crawl URL index, sitemap, recursive link keşfi
- **Keşif zinciri (referrer takibi)**: her URL'in hangi sayfadan bulunduğu kaydedilir; `/admin/discovery-chain?url=...` endpoint'i zinciri tohuma kadar geriye yürür — siteden siteye sıçrama görünür hale gelir
- **Domain başına sayfa sınırı** (`max_pages_per_domain`, öntanımlı 50): büyük bir site crawl bütçesinin tamamını yemesin; limit dolunca kalan URL'ler `capped` durumuna geçer
- **Query-aware crawling**: frontier önceliği sorgu ilintisi + konum + site türü + derinlik sinyalleriyle hesaplanır
- **Çok düşük disk**: ~0.9 KB/sayfa (Tantivy + SQLite). Ham HTML/resim/video/PDF/arsiv ASLA diske yazılmaz
- **Medya filtreleri**: Content-Type body indirilmeden kontrol edilir; yasaklı uzantılar kuyruğa girmez; 2 MB akış limiti; redirect→binary reddi
- **Politeness**: robots.txt, per-domain concurrency (2), istek gecikmesi (1 sn), retry/backoff
- **SSRF koruması**: private IP'ler reddedilir, bağlantı doğrulanmış IP'ye sabitlenir
- **Pause / Stop / Resume**: kontrol SQLite üzerinden — process'ler arası çalışır, Ctrl+C graceful shutdown
- **Crash recovery**: yarıda kalan crawl "INTERRUPTED" olarak bulunur, kaldığı yerden devam eder
- **Canlı akış**: 22 olay tipi (SSE) — crawler'ın o an ne yaptığını görürsünüz
- **Gerçek disk/RAM/CPU istatistikleri** (psutil) + "Raw HTML: 0 B" doğrulaması
- **BM25 + boost'lar**: title/h1/URL/açıklama boost'u, konum/site-türü/tazelik bonusu, domain çeşitliliği
- **Türkçe-farkındal**: ç/ğ/ı/İ/ö/ş/ü tutarlı fold (donerci = dönerci eşleşir), hafif Türkçe stemmer, windows-1254/ISO-8859-9 charset çözümleme

## Proje Yapısı

```
atilla-search/
├── src/                  # Rust: crawler + Tantivy index + daemon (lib + bin)
│   ├── main.rs           #   CLI: init/serve/crawl/discover/search/status/...
│   ├── serve.rs          #   axum daemon (/health, GET+POST /search) + supervisor
│   ├── crawler.rs        #   crawl motoru (pause/stop/resume, politeness)
│   ├── fetch.rs          #   HTTP fetcher (content-type/size/SSRF/redirect filtreleri)
│   ├── parser.rs         #   HTML ayristirici + charset cozumleme + snippet
│   ├── indexer.rs        #   Tantivy: sema, BM25 arama, cesitlilik
│   ├── frontier.rs       #   SQLite URL kuyrugu
│   ├── relevance.rs      #   ilgi puani + frontier onceligi
│   ├── classifier.rs     #   site turu siniflandirici (kural tabanli)
│   ├── robots.rs         #   robots.txt ayristirici
│   ├── ssrf.rs           #   private IP korumasi
│   ├── textnorm.rs       #   Turkce fold/tokenize/stemmer
│   ├── urlnorm.rs        #   URL normalizasyon + uzanti filtresi
│   ├── discovery.rs      #   sitemap/robots keşfi (Rust tarafi)
│   ├── control.rs        #   IDLE/RUN/PAUSE/STOP durum makinesi
│   ├── events.rs         #   canli olay halkasi (SSE kaynagi)
│   └── db.rs             #   SQLite (WAL) semasi
├── api/                  # Python FastAPI
│   ├── main.py           #   /search, /api/crawl/*, SSE, /admin/*
│   ├── query_engine.py   #   dogal dil sorgu yorumlama (RuleBasedQueryEngine)
│   ├── discovery.py      #   OSM Overpass + Common Crawl + sitemap keşfi
│   ├── search_client.py  #   Rust daemon /search proxy'si
│   ├── sysstats.py       #   disk/RAM/CPU (psutil) + yasakli dosya taramasi
│   ├── db.py             #   SQLite erisimi (Rust ile ayni DB)
│   └── data/locations.json  # sehir/ilce/ulke sozlukleri (Samsun odakli)
├── frontend/             # Next.js 16 + TypeScript + Tailwind 4
│   └── app/
│       ├── page.tsx      #   Google benzeri arama + akilli acilis ekrani
│       ├── results/      #   sonuclar (kapsam ozeti, canli yenileme)
│       └── dashboard/    #   yonetim: akis, kontroller, disk/RAM/CPU, ...
├── tests/                # Rust entegrasyon testleri (gercek HTTP sunucusu)
├── api/tests/            # Python testleri (query engine + API)
├── config/default.toml   # tum davranislarin yapilandirmasi
├── scripts/              # dev.ps1, stop.ps1, benchmark.py, verify_system.py
├── docs/                 # mimari + sema dokumantasyonu
├── Cargo.toml            # Rust (tokio, axum, reqwest, scraper, tantivy, rusqlite)
├── pyproject.toml        # Python (fastapi, uvicorn, httpx, psutil)
└── README.md
```

## Windows 11 Kurulumu

### Gereksinimler

| Araç | Sürüm | Kurulum |
|------|-------|---------|
| Rust | 1.100+ | https://rustup.rs (`rustup default stable`) |
| Python | 3.11+ | https://python.org (3.14 test edildi) |
| Node.js | 20+ | https://nodejs.org (24 test edildi) |
| Git | opsiyonel | https://git-scm.com |

MSVC Build Tools Rust kurulumunda otomatik gelir (`x86_64-pc-windows-msvc`).

### Kurulum Adımları

```powershell
cd atilla-search

# 1) Rust bağımlılıkları + release derlemesi (~2 dk)
cargo build --release

# 2) Python sanal ortam + bağımlılıklar
python -m venv .venv
.\.venv\Scripts\activate
pip install -e ".[dev]"          # veya: pip install fastapi "uvicorn[standard]" httpx psutil pytest pytest-asyncio

# 3) Frontend bağımlılıkları
cd frontend
npm install
cd ..
```

## Çalıştırma

### Kolay yol (üç süreci birden başlatır)

```powershell
.\scripts\dev.ps1
```

- Arama UI: **http://localhost:3000**
- Yönetim paneli + canlı akış: **http://localhost:3000/dashboard**
- FastAPI dokümantasyonu: http://127.0.0.1:8000/docs
- Rust daemon sağlık: http://127.0.0.1:8900/health

Durdurmak için: `.\scripts\stop.ps1` (crawler'a önce graceful STOP sinyali gönderir).

### Manuel yol (üç ayrı CMD)

```powershell
# CMD 1 — Rust daemon (crawler + Tantivy search)
.\target\release\atilla-search.exe serve

# CMD 2 — FastAPI
.\.venv\Scripts\python.exe -m uvicorn api.main:app --host 127.0.0.1 --port 8000

# CMD 3 — Next.js
cd frontend; npm run dev
```

### CLI kullanımı (daemon gerekmez)

```powershell
atilla-search.exe init                                        # dizin + şema oluştur
atilla-search.exe crawl --query "Samsun döner" --seed "https://samsun.bel.tr/" --max-pages 100
atilla-search.exe discover --url https://example.com/         # sitemap keşfi
atilla-search.exe search "samsun döner"                       # indekste ara
atilla-search.exe status                                      # kontrol + frontier durumu
atilla-search.exe stats                                       # index/disk özeti
atilla-search.exe pause | resume | stop                       # daemon'u kontrol et
atilla-search.exe clean-temp                                  # temp dizinini temizle
```

Not: `pause/resume/stop` komutları kontrolü SQLite'a yazar; çalışan daemon
300 ms'de bir okuyup uygular. Daemon yoksa komut bir sonraki açılışta
geçerli kalır (kalıcı kontrol).

## Kullanım Senaryosu (ilk çalışan senaryo — spec 90)

1. **http://localhost:3000** açın → "Ne aramak istiyorsunuz?"
2. `Samsun'daki dönerciler` yazın → **Ara**
3. Sistem sorguyu analiz eder ve şunu gösterir:

   ```
   Algılanan kapsam: Türkiye → Samsun
   Konu: donerciler (+ restoran, kebap, ızgara, ...)
   Site türü: Restoran
   Dil: Türkçe
   Maksimum tarama: 1.000 sayfa
   [ BAŞLAT ]  [ GELİŞMİŞ AYARLAR ]
   ```

4. **BAŞLAT** → keşif (OSM + Common Crawl + sitemap) → crawl başlar
5. **http://localhost:3000/dashboard**'da canlı akışı izleyin:
   hangi URL taranıyor, kaç URL sırada, hangi dosyalar reddedildi,
   hangi sayfalar indekslendi
6. Sonuç sayfası crawl sürerken canlı güncellenir; `Samsun döner` gibi
   aramalar gerçek sonuçlar döner
7. **DURAKLAT** → aktif istekler biter, index commit edilir, frontier kaydedilir;
   **DEVAM ET** ile aynı oturumdan devam
8. **DURDUR** → kontrollü sonlanma; programı kapatıp açınca
   "Önceki crawl bulundu → [DEVAM ET]" bandı görünür

## Crawler Nasıl Çalışıyor?

1. **Discovery** (Python, arka planda): web arama motoru (öntanımlı
   DuckDuckGo; Google CSE/SearXNG/Brave anahtarla) — sorgunun ilk ~10 sonucu
   en yüksek öncelikli tohumlar (95) olur; OSM Overpass'te seçilen şehirdeki
   `website` etiketli işletmeler; Common Crawl URL index'inden kurumsal
   desenler (`*.samsun.bel.tr`) ve tohum domain'lerinin bilinen sayfaları;
   sitemap.xml. Sonuçlar frontier'a girer — **doğrudan index'e yazılmaz**.
2. **Frontier** (SQLite): her URL öncelik puanıyla kuyruklanır
   (sorgu ilintisi + konum + site türü + OSM koordinat bonusu − derinlik cezası)
   ve **hangi sayfadan keşfedildiği** (`referrer`) kaydedilir.
   LOCAL kapsamda düşük öncelikli çapraz-domain linkler elenir; aynı
   domain'in alt sayfaları her zaman kabul edilir. Bir domain
   `max_pages_per_domain` (50) sayfaya ulaşınca kalan URL'leri `capped`
   olur — crawl bütçesi tek büyük siteye akıtılmaz.
3. **Fetch** (Rust): her adımda sema kontrolü → SSRF (DNS çöz, private IP
   reddet, IP'yi sabitle) → istek → **Content-Type body'den ÖNCE kontrol** →
   Content-Length kontrolü → 2 MB akış limiti → redirect'ler manuel takip
   (her adımda filtreler yeniden).
4. **Parse** (RAM): script/style/nav/footer atılır; title, meta, h1/h2, metin,
   linkler çıkarılır; charset (utf-8/windows-1254/iso-8859-9) doğru çözülür.
   Body kapsamdan çıkınca RAM'den atılır.
5. **Dedupe**: normalize URL + canonical URL + içerik hash'i (aynı içerik →
   tek doküman, URL'ler `url_doc` tablosunda korunur).
6. **Relevance**: spec §37 ağırlıklarıyla puanlanır; eşiğin altındakiler
   indekslenmez.
7. **Index**: Tantivy'ye metadata + indekslenmiş gövde yazılır
   (gövde **INDEXED=true, STORED=false**); snippet crawl anında üretilir.

## Query Engine Nasıl Çalışıyor?

`api/query_engine.py` — `RuleBasedQueryEngine` (ileride `LLMQueryEngine`
ile değiştirilebilir modüler arayüz):

- Şehir/ilçe/ülke sözlüğü (`api/data/locations.json`): Samsun + 17 ilçesi,
  büyük TR şehirleri, Almanya şehirleri; Türkçe yerel ekler
  ("Samsun'daki", "Hamburg'da") regex ile soyulur
- Konu: stopword + konum temizliği sonrası kalan terimler; eş anlamlılarla
  genişletilir (döner → restoran, kebap, ızgara...)
- Intent: `local_business_search` / `web_search` / `informational_search`
- Site türü: anahtar kelime sinyalleri (Restoran/kişisel/docs/...)
- Kapsam: **LOCAL** (fiziksel konum şart) / **TOPICAL** (konu hakkında her yer) /
  **GLOBAL**; belirsiz işletme sorgusunda ("burger") tek netleştirme sorusu
- Çıktı: yorum (`interpreted_query`) + **crawl stratejisi**
  (arama sorgusu ile crawler öncelik terimleri ayrı şeydir — spec §18)

## Search Index Nasıl Çalışıyor?

- **Tantivy 0.27**, özel `fold` tokenizer'ı: SimpleTokenizer + Türkçe
  case-folding (İ→i, ı→i, ç→c...) — indeks ve sorgu aynı fold'u kullanır,
  "donerci" = "dönerci" eşleşir
- Alanlar: `url*(stored)`, `url_text`, `title*(stored)`, `description`,
  `body` (**indexed, stored=false**), `h1`, `snippet*(stored)`,
  `domain/lang/site_type/country/region/city*(stored)`, `doc_id`,
  `relevance`, `crawl_date`
- Pozisyonlar kapalı (`WithFreqs`) → BM25 çalışır, disk minimal
- Sıralama: BM25 × alan boost'ları (title 4, h1 3, url 2.5, desc 2, body 1)
  + hafif stem varyantı genişletmesi + konum ×1.25 + site türü ×1.15 +
  tazelik ×1.05 + **domain çeşitliliği** (ilk sayfada aynı domain max 2)

## Disk Neden Bu Kadar Az?

| Ne saklanır | Ne saklanmaz |
|---|---|
| url, canonical, domain, title, description, snippet (~400 krk), dil, site türü, ülke/il/ilçe, crawl tarihi, content hash, HTTP durum, relevance puanı | ham HTML, HTML önbelleği, resim, video, ses, PDF, arşiv, JS, CSS, font |

Ölçümlü değerler (benchmark): **~0.9 KB/sayfa** toplam (Tantivy+SQLite).
Ham HTML diskte **0 bayt** — `GET /admin/disk` ve testler bunu doğrular.

## Pause / Stop / Resume / Ctrl+C Nasıl Çalışıyor?

- Kontrol SQLite `control` tablosu üzerinden: `desired` (Python/CLI yazar)
  ve `actual` (daemon yazar). Süreçler arası ve kapanma sonrası kalıcıdır.
- **PAUSE**: yeni URL alınmaz → aktif istekler biter → Tantivy commit →
  SQLite commit → frontier durumu kaydedilir → `PAUSED`
- **STOP**: aktif görevler kontrollü sonlanır → commit → kayıt → `STOPPED`
- **RESUME**: frontier zaten kalıcı; tamamlanmış URL'ler yeniden taranmaz
- **CTRL+C**: daemon'a `STOP` + motorun güvenli durması (30 sn timeout) →
  axum graceful shutdown → çıkış. `serve` açılırken kontrol durumu sıfırlanır
  (önceki oturumdan kalan STOP yeni süreci öldürmez).
- **Crash**: açılışta `running/paused` işler `interrupted` işaretlenir;
  panelde "Önceki crawl bulundu → DEVAM ET" görünür.

## Test Etme

```powershell
# Rust: 40 test (birim + entegrasyon; entegrasyon testleri GERCEK lokal
# HTTP sunucusunda crawl calistirir: medya reddi, robots, boyut limiti,
# redirect, dedupe, arama, pause/resume/stop, ham-HTML-yok kontrolu,
# referrer zinciri, domain cap)
cargo test --release

# Python: 21 test (query engine senaryolari + API endpointleri + kesif zinciri)
.\.venv\Scripts\python.exe -m pytest api\tests\ -v

# Son sistem dogrulamasi (calisan daemon + API gerekir):
.\.venv\Scripts\python.exe scripts\verify_system.py

# Referrer takibi + domain cap dogrulamasi (gercek internet crawl'i):
.\.venv\Scripts\python.exe scripts\verify_referrer_cap.py

# Frontend derleme kontrolu
cd frontend; npm run build
```

Entegrasyon testi (spec §74-79) lokal sunucuda doğrular: HTML indirilir ve
ayrıştırılır; image/video/PDF/ZIP bağlantıları parse edilir ama **asla
kuyruğa girmez**; content-type filtresi body'den önce çalışır; 2 MB sınırı
(Content-Length + akış); redirect→binary reddi; robots.txt engeli; içerik
dedupe; BM25 arama + domain çeşitliliği; pause/resume/stop; ve **data
dizininde yasaklı dosya türü varsa test başarısız olur** (raw HTML = 0 B).

## Benchmark

```powershell
.\.venv\Scripts\python.exe scripts\benchmark.py --pages 100 1000
```

Her seviyede GERÇEK ölçüm: crawl süresi, sayfa/dk, Tantivy/SQLite disk
boyutu (dosya sistemi), bayt/sayfa, arama p50/p95. 100.000 sayfa seviyesi
için aynı komut `--pages 100000` ile çalışır (süre uzundur).

## Yapılandırma

Tüm davranışlar `config/default.toml` üzerinden değiştirilir (spec §70):
`max_pages`, `max_depth`, `max_html_response_mb`, per-domain concurrency,
istek gecikmesi, timeout, redirect/retry limitleri, robots saygısı,
`store_raw_html=false` (zorunlu), `index_positions=false`, olay tamponu
(5000), `shutdown_timeout_seconds`, `idle_exit_seconds`, Overpass mirror
listesi, Common Crawl limitleri. Veri dizini `data_dir` ile değiştirilir
(örn. `D:\AtillaSearchData`). Ortam değişkeni: `ATILLA_CONFIG`.

## Bilinen Sınırlamalar

- İlk sürüm metin aramadır: görsel/video arama, PDF tam metin, embeddings,
  vektör DB, LLM sıralama YOK (mimari eklenebilecek şekilde modüler: 
  `Ranker`/`SiteClassifier`/`QueryEngine`/`DiscoverySource`/`MetadataStore`
  arayüzleri ayrıştırılmış)
- GPU kullanılmaz (CPU + RAM); RTX 3070 ileride semantic reranking için değerlendirilebilir
- gzip'li sitemap'ler (`.xml.gz`) desteklenmez
- Common Crawl anahtar kelime araması yapamaz (CDX yalnızca host-desen
  sorgular); konum kurumsal desenleri + OSM domain genişletmesi kullanılır
- tek daemon tek yazıcı varsayımıyla tasarlandı (çoklu daemon aynı index'e
  yazamaz); frontier PostgreSQL'e taşınabilir (`MetadataStore` ayrımı)
- JS ile render edilen içerik taranmaz (HTTP + HTML ayrıştırma)
- ~10.000 sayfa üstü için `global_concurrency` ve commit aralıklarıyla
  oynayıp benchmark önerilir

## Katmanlar ve Portlar

| Süreç | Port | Sorumluluk |
|---|---|---|
| Rust daemon (`serve`) | 8900 | crawler + Tantivy sahibi; GET/POST `/search`, `/health` |
| FastAPI | 8000 | query understanding, discovery, SSE, admin, `/search` proxy'si |
| Next.js | 3000 | arama UI + yönetim paneli |

Entegrasyon omurgası: **SQLite (WAL)** — frontier, olaylar, kontrol, işler,
istatistikler. Rust yazar/okur, Python yazar/okur; `busy_timeout` ile güvenli.
