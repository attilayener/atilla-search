"use client";

import { Suspense, useCallback, useEffect, useState } from "react";
import { useSearchParams } from "next/navigation";
import Link from "next/link";
import {
  CrawlStatus,
  SearchResponse,
  apiGet,
} from "../../lib/api";

function ResultsInner() {
  const params = useSearchParams();
  const q = params.get("q") ?? "";
  const page = Math.max(1, Number(params.get("page") ?? "1"));

  const [data, setData] = useState<SearchResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [status, setStatus] = useState<CrawlStatus | null>(null);

  const load = useCallback(async () => {
    if (!q) return;
    setLoading(true);
    try {
      const r = await apiGet<SearchResponse>(
        `/search?q=${encodeURIComponent(q)}&page=${page}`,
      );
      setData(r);
    } catch {
      setData(null);
    } finally {
      setLoading(false);
    }
  }, [q, page]);

  useEffect(() => {
    load();
  }, [load]);

  // Crawl surerken periyodik yenile (crawler index'e dokuman ekliyor)
  useEffect(() => {
    let active = true;
    const tick = async () => {
      try {
        const s = await apiGet<CrawlStatus>("/api/crawl/status");
        if (active) setStatus(s);
      } catch {
        /* yok */
      }
    };
    tick();
    const id = setInterval(tick, 4000);
    return () => {
      active = false;
      clearInterval(id);
    };
  }, []);

  // Crawl aktifken arama sonuclarini da yenile
  const crawling =
    status?.control.actual === "CRAWLING" ||
    status?.control.actual === "STARTING" ||
    status?.control.actual === "PAUSED";
  useEffect(() => {
    if (!crawling) return;
    const id = setInterval(load, 5000);
    return () => clearInterval(id);
  }, [crawling, load]);

  const i = data?.interpreted_query;
  const totalPages = data ? Math.ceil(data.total / (data.page_size || 10)) : 0;

  return (
    <main className="min-h-screen">
      {/* Ust bar: arama kutusu */}
      <div className="border-b border-neutral-200 px-6 py-4 flex items-center gap-4 sticky top-0 bg-white z-10">
        <Link href="/" className="text-xl font-bold text-blue-700 whitespace-nowrap">
          ATİLLA<span className="text-neutral-400 font-normal"> ARAMA</span>
        </Link>
        <form
          className="flex-1 flex gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            const input = (e.currentTarget.elements[0] as HTMLInputElement);
            if (input.value.trim())
              window.location.href = `/results?q=${encodeURIComponent(input.value.trim())}`;
          }}
        >
          <input
            defaultValue={q}
            className="flex-1 rounded-full border border-neutral-300 px-4 py-2 focus:border-blue-500 focus:outline-none"
          />
        </form>
        <Link
          href="/dashboard"
          className="text-sm text-neutral-500 hover:text-neutral-800 whitespace-nowrap"
        >
          Yönetim
        </Link>
      </div>

      <div className="max-w-3xl mx-auto px-6 py-4">
        {/* Arama kapsamı özeti (spec 43) */}
        {i && (
          <div className="text-sm text-neutral-600 space-y-1 border-b border-neutral-100 pb-3 mb-4">
            {i.city || i.country ? (
              <p>
                <span className="text-neutral-400">Arama kapsamı: </span>
                <span className="font-medium">
                  {i.country ?? "Tüm web"}
                  {i.city ? ` → ${i.city}` : ""}
                </span>
              </p>
            ) : null}
            {i.topic.length > 0 && (
              <p>
                <span className="text-neutral-400">Konu: </span>
                {i.topic.join(" / ")}
              </p>
            )}
            <p>
              <span className="text-neutral-400">
                {data ? `Yaklaşık ${data.total.toLocaleString("tr-TR")} sonuç` : ""}
              </span>
              {data && data.took_ms != null && (
                <span className="text-neutral-400">
                  {" "}
                  ({data.took_ms} ms)
                </span>
              )}
            </p>
          </div>
        )}

        {/* Crawl durumu bandı */}
        {status && crawling && (
          <div className="mb-4 rounded-lg border border-blue-200 bg-blue-50 px-4 py-3 text-sm text-blue-800 flex items-center justify-between">
            <span>
              Crawler çalışıyor: {status.job?.pages_crawled ?? 0}/
              {status.job?.max_pages ?? "?"} sayfa,{" "}
              {status.frontier.pending ?? 0} sırada — sonuçlar canlı
              güncelleniyor
            </span>
            <Link href="/dashboard" className="underline whitespace-nowrap">
              Akışı gör →
            </Link>
          </div>
        )}

        {status && !status.daemon_alive && (
          <div className="mb-4 rounded-lg border border-amber-200 bg-amber-50 px-4 py-3 text-sm text-amber-800">
            Rust daemon çalışmıyor. Arama yalnızca mevcut indeks üzerinde
            yapılır; yeni tarama için{" "}
            <code className="bg-amber-100 px-1 rounded">
              cargo run --release -- serve
            </code>{" "}
            komutunu çalıştırın.
          </div>
        )}

        {/* Sonuclar */}
        {loading && !data && <p className="text-neutral-400">Aranıyor...</p>}

        {data && data.error && (
          <div className="rounded-lg border border-red-200 bg-red-50 px-4 py-3 text-sm text-red-700">
            {data.error}
          </div>
        )}

        {data && data.results.length === 0 && !data.error && (
          <div className="py-10 text-center text-neutral-400">
            <p className="text-lg">Sonuç bulunamadı.</p>
            <p className="text-sm mt-1">
              Crawler henüz bu konuyu indekslememiş olabilir. Ana sayfadan
              yeni bir tarama başlatın.
            </p>
          </div>
        )}

        <ol className="space-y-6">
          {data?.results.map((r, idx) => (
            <li key={r.url} className="group">
              <div className="text-xs text-neutral-500">
                {(page - 1) * (data.page_size || 10) + idx + 1}. {r.domain}
                {r.site_type ? ` · ${r.site_type}` : ""}
              </div>
              <a
                href={r.url}
                target="_blank"
                rel="noopener noreferrer"
                className="text-lg text-blue-800 visited:text-purple-800 hover:underline"
              >
                {r.title || r.url}
              </a>
              <p className="text-sm text-green-800/80 text-xs">{r.url}</p>
              <p className="text-sm text-neutral-700 mt-1 leading-relaxed">
                {r.snippet}
              </p>
              <p className="text-xs text-neutral-400 mt-1">
                puan: {r.score.toFixed(2)}
              </p>
            </li>
          ))}
        </ol>

        {/* Sayfalama */}
        {totalPages > 1 && (
          <div className="mt-10 flex justify-center gap-2 text-sm">
            {page > 1 && (
              <Link
                href={`/results?q=${encodeURIComponent(q)}&page=${page - 1}`}
                className="rounded px-3 py-1.5 hover:bg-neutral-100"
              >
                ‹ Önceki
              </Link>
            )}
            <span className="px-3 py-1.5 text-neutral-500">
              {page} / {totalPages}
            </span>
            {page < totalPages && (
              <Link
                href={`/results?q=${encodeURIComponent(q)}&page=${page + 1}`}
                className="rounded px-3 py-1.5 hover:bg-neutral-100"
              >
                Sonraki ›
              </Link>
            )}
          </div>
        )}
      </div>
    </main>
  );
}

export default function ResultsPage() {
  return (
    <Suspense
      fallback={<main className="p-10 text-neutral-400">Yükleniyor...</main>}
    >
      <ResultsInner />
    </Suspense>
  );
}
