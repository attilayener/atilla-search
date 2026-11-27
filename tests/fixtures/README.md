# Lokal test corpusu (spec 74)

Bu dizin, gerçek internete geçmeden önce crawler'ı yerel olarak test
etmek için küçük bir web sitesi taklididir.

Kullanım:

```powershell
cd tests\fixtures
python -m http.server 8099
```

Sonra crawler'ı bu adrese yönlendirin:

```powershell
.\target\release\atilla-search.exe crawl `
    --query "Samsun döner" `
    --seed "http://127.0.0.1:8099/" `
    --max-pages 20 `
    --config tests\fixtures\test-config.toml
```

(`test-config.toml` içinde `allow_private_hosts = true` ayarlıdır —
localhost'a bağlanabilmek için yalnızca testte kullanılır.)

Beklenen davranış:
- HTML sayfaları indirilir, ayrıştırılır, indekslenir
- `image.jpg`, `video.mp4`, `test.pdf`, `test.zip` bağlantıları parse
  edilir ama ASLA kuyruğa girmez (uzanti filtresi)
- `robots.txt` nedeniyle `/private` asla ziyaret edilmez
- `data/` dizininde ham HTML/medya dosyası oluşmaz (0 bayt)
