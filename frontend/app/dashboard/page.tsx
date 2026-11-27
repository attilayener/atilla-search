"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import Link from "next/link";
import {
  API_BASE,
  CrawlStatus,
  LiveStats,
  apiGet,
  apiPost,
  formatEventMessage,
  humanBytes,
} from "../../lib/api";

interface LiveEvent {
  id: number;
  ts: string;
  type: string;
  url?: string;
  domain?: string;
  data?: Record<string, unknown>;
}

interface DiskInfo {
  disk: {
    tantivy: string;
    sqlite: string;
    temp: string;
    logs: string;
    raw_html: string;
    images: string;
    video: string;
    pdf: string;
    total: string;
    raw_html_is_zero: boolean;
  };
  system: {
    cpu_percent: number;
    ram_used: string;
    ram_total: string;
    ram_percent: number;
    platform: string;
  };
  api_process: { api_ram_rss: string; api_cpu_percent: number };
}

const EVENT_FILTERS: { key: string; label: string; types: string[] }[] = [
  { key: "ALL", label: "Tümü", types: [] },
  { key: "CRAWL", label: "Crawl", types: ["CRAWL_START", "CRAWL_SUCCESS", "CONTENT_ACCEPTED"] },
  { key: "DISCOVERY", label: "Keşif", types: ["DISCOVERY", "QUEUE_ADD", "QUEUE_REMOVE"] },
  { key: "INDEX", label: "Index", types: ["INDEX_START", "INDEX_DONE", "PARSER_START", "PARSER_DONE"] },
  { key: "ERROR", label: "Hata", types: ["CRAWL_ERROR", "RETRY"] },
  { key: "FILTER", label: "Filtre", types: ["CONTENT_REJECTED"] },
  { key: "ROBOTS", label: "Robots", types: ["ROBOTS_BLOCKED", "ROBOTS_ALLOWED"] },
  { key: "RELEVANCE", label: "İlgi", types: ["RELEVANCE_CALCULATED", "DUPLICATE"] },
];

const STATE_COLORS: Record<string, string> = {
  IDLE: "bg-neutral-100 text-neutral-600",
  STARTING: "bg-blue-100 text-blue-700",
  DISCOVERING: "bg-purple-100 text-purple-700",
  CRAWLING: "bg-green-100 text-green-700",
  PAUSED: "bg-amber-100 text-amber-700",
  STOPPING: "bg-orange-100 text-orange-700",
  STOPPED: "bg-neutral-200 text-neutral-700",
  ERROR: "bg-red-100 text-red-700",
  COMPLETED: "bg-emerald-100 text-emerald-700",
};

export default function DashboardPage() {
  const [status, setStatus] = useState<CrawlStatus | null>(null);
  const [disk, setDisk] = useState<DiskInfo | null>(null);
  const [events, setEvents] = useState<LiveEvent[]>([]);
  const [filter, setFilter] = useState("ALL");
  const [search, setSearch] = useState("");
  const [frontier, setFrontier] = useState<{
    top_priority: { url: string; domain: string; priority: number }[];
    recent_discovered: {
      url: string;
      domain: string;
      source?: string;
      referrer?: string | null;
      ts: string;
    }[];
    counts: Record<string, number>;
  } | null>(null);
  const [recentIndexed, setRecentIndexed] = useState<{
    recent_indexed: { title: string; domain: string; url: string; site_type: string | null }[];
    docs: number;
  } | null>(null);
  const [rejected, setRejected] = useState<{
    rejected: { url: string; content_type: string; reason: string }[];
    robots_blocked: { url: string }[];
  } | null>(null);
  const [domains, setDomains] = useState<{
    domains: { domain: string; crawled: number; queued: number; rejected: number }[];
  } | null>(null);
  const [history, setHistory] = useState<{
    history: {
      crawl_id: string;
      query: string;
      status: string;
      pages_crawled: number;
      pages_indexed: number;
      started: string | null;
      disk_size: string;
    }[];
  } | null>(null);
  const [busy, setBusy] = useState(false);
  const streamRef = useRef<HTMLDivElement>(null);

  // Durum + admin verileri (2 sn'de bir)
  useEffect(() => {
    let active = true;
    const load = async () => {
      try {
        const s = await apiGet<CrawlStatus>("/api/crawl/status");
        if (active) setStatus(s);
      } catch {
        /* pass */
      }
      try {
        const d = await apiGet<DiskInfo>("/admin/disk");
        if (active) setDisk(d);
      } catch {
        /* pass */
      }
    };
    load();
    const id = setInterval(load, 2000);
    return () => {
      active = false;
      clearInterval(id);
    };
  }, []);

  // Admin listeleri (5 sn'de bir)
  useEffect(() => {
    let active = true;
    const load = async () => {
      const gets: [string, (d: unknown) => void][] = [
        ["/admin/frontier?limit=10", (d) => setFrontier(d as never)],
        ["/admin/index", (d) => setRecentIndexed(d as never)],
        ["/admin/rejected?limit=12", (d) => setRejected(d as never)],
        ["/admin/domains?limit=10", (d) => setDomains(d as never)],
        ["/admin/history?limit=10", (d) => setHistory(d as never)],
      ];
      for (const [path, setter] of gets) {
        try {
          const r = await apiGet<unknown>(path);
          if (active) setter(r);
        } catch {
          /* pass */
        }
      }
    };
    load();
    const id = setInterval(load, 5000);
    return () => {
      active = false;
      clearInterval(id);
    };
  }, []);

  // SSE canli akis
  useEffect(() => {
    const es = new EventSource(`${API_BASE}/api/events/stream`);
    es.onmessage = (msg) => {
      try {
        const ev = JSON.parse(msg.data) as LiveEvent;
        setEvents((prev) => [...prev.slice(-1500), ev]);
      } catch {
        /* pass */
      }
    };
    es.onerror = () => {
      /* EventSource otomatik yeniden baglanir */
    };
    return () => es.close();
  }, []);

  // Akis kutisini en alta kaydir
  useEffect(() => {
    const el = streamRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [events]);

  const filtered = useMemo(() => {
    const f = EVENT_FILTERS.find((x) => x.key === filter);
    return events
      .filter((e) => !f || f.types.length === 0 || f.types.includes(e.type))
      .filter((e) =>
        search
          ? `${e.url ?? ""} ${e.domain ?? ""} ${JSON.stringify(e.data ?? "")}`
              .toLowerCase()
              .includes(search.toLowerCase())
          : true,
      )
      .slice(-400);
  }, [events, filter, search]);

  async function control(action: "pause" | "resume" | "stop") {
    setBusy(true);
    try {
      await apiPost(`/api/crawl/${action}`, {});
    } finally {
      setBusy(false);
    }
  }

  const s = status;
  const live: LiveStats | null = s?.live_stats ?? null;
  const job = s?.job;
  const state = s?.control.actual ?? "IDLE";
  const current = live?.current;

  return (
    <main className="min-h-screen bg-neutral-50">
      {/* Ust bar */}
      <div className="border-b border-neutral-200 bg-white px-6 py-3 flex items-center gap-4">
        <Link href="/" className="text-lg font-bold text-blue-700 whitespace-nowrap">
          ATİLLA<span className="text-neutral-400 font-normal"> ARAMA</span>
        </Link>
        <span className="text-sm text-neutral-400">Yönetim Paneli</span>
        <div className="flex-1" />
        {!s?.daemon_alive && (
          <span className="text-xs rounded-full bg-amber-100 text-amber-700 px-3 py-1">
            daemon kapalı
          </span>
        )}
        <Link href="/" className="text-sm text-blue-700 hover:underline">
          Aramaya dön
        </Link>
      </div>

      <div className="max-w-7xl mx-auto px-6 py-6 grid grid-cols-1 lg:grid-cols-3 gap-6">
        {/* ============ SOL SUTUN: durum + akis ============ */}
        <div className="lg:col-span-2 space-y-6">
          {/* Crawler durumu + kontrol (spec 44) */}
          <section className="rounded-xl border border-neutral-200 bg-white p-5">
            <div className="flex items-center gap-3 flex-wrap">
              <h2 className="font-semibold">CRAWLER DURUMU</h2>
              <span
                className={`rounded-full px-3 py-1 text-xs font-medium ${STATE_COLORS[state] ?? "bg-neutral-100"}`}
              >
                ● {state}
              </span>
              <span className="text-xs text-neutral-400">
                {job ? `"${job.query}" (${job.status})` : "job yok"}
              </span>
              <div className="flex-1" />
              <button
                onClick={() => control("pause")}
                disabled={busy || state !== "CRAWLING"}
                className="rounded-lg border border-amber-300 bg-amber-50 px-4 py-1.5 text-sm hover:bg-amber-100 disabled:opacity-30"
              >
                DURAKLAT
              </button>
              <button
                onClick={() => control("resume")}
                disabled={busy || state !== "PAUSED"}
                className="rounded-lg border border-blue-300 bg-blue-50 px-4 py-1.5 text-sm hover:bg-blue-100 disabled:opacity-30"
              >
                DEVAM ET
              </button>
              <button
                onClick={() => control("stop")}
                disabled={busy || state === "IDLE" || state === "STOPPED"}
                className="rounded-lg border border-red-300 bg-red-50 px-4 py-1.5 text-sm hover:bg-red-100 disabled:opacity-30"
              >
                DURDUR
              </button>
            </div>

            {/* Crash recovery bandi (spec 49) */}
            {s?.resumable && (
              <div className="mt-3 rounded-lg border border-purple-200 bg-purple-50 px-4 py-3 text-sm flex items-center gap-3">
                <span className="flex-1">
                  Önceki crawl bulundu — &quot;{s.resumable.query}&quot;
                  ({s.resumable.crawl_id})
                </span>
                <button
                  onClick={() => control("resume")}
                  className="rounded-lg bg-purple-600 px-3 py-1.5 text-white text-xs hover:bg-purple-700"
                >
                  DEVAM ET
                </button>
              </div>
            )}

            {/* Su anki URL paneli (spec 55) */}
            {current && current.url && (
              <div className="mt-4 rounded-lg bg-neutral-900 text-neutral-100 p-4 text-xs font-mono grid grid-cols-2 md:grid-cols-4 gap-x-6 gap-y-2">
                <div className="col-span-2 md:col-span-4 truncate">
                  <span className="text-neutral-500">Şu an: </span>
                  {current.url}
                </div>
                <div>
                  <span className="text-neutral-500">Domain: </span>
                  {current.domain}
                </div>
                <div>
                  <span className="text-neutral-500">HTTP: </span>
                  {current.http_status ?? "-"}
                </div>
                <div>
                  <span className="text-neutral-500">İçerik: </span>
                  {current.content_type ?? "-"}
                </div>
                <div>
                  <span className="text-neutral-500">Yanıt: </span>
                  {current.response_bytes != null
                    ? humanBytes(current.response_bytes)
                    : "-"}
                </div>
                <div>
                  <span className="text-neutral-500">Depth: </span>
                  {current.depth ?? "-"}
                </div>
                <div>
                  <span className="text-neutral-500">Öncelik: </span>
                  {current.priority?.toFixed(0) ?? "-"}
                </div>
                <div>
                  <span className="text-neutral-500">İlgi puanı: </span>
                  {current.relevance_score?.toFixed(1) ?? "-"}
                </div>
                <div>
                  <span className="text-neutral-500">Aktif istek: </span>
                  {live?.in_flight ?? 0}
                </div>
              </div>
            )}
          </section>

          {/* AKIŞ (spec 51-53, 63) */}
          <section className="rounded-xl border border-neutral-200 bg-white p-5">
            <div className="flex items-center gap-3 flex-wrap">
              <h2 className="font-semibold">AKIŞ</h2>
              <div className="flex-1" />
              <input
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder="akışta ara: example.com, pdf, 403..."
                className="rounded border border-neutral-300 px-3 py-1 text-xs w-52"
              />
            </div>
            <div className="mt-2 flex flex-wrap gap-1">
              {EVENT_FILTERS.map((f) => (
                <button
                  key={f.key}
                  onClick={() => setFilter(f.key)}
                  className={`rounded-full px-3 py-1 text-xs ${
                    filter === f.key
                      ? "bg-blue-600 text-white"
                      : "bg-neutral-100 hover:bg-neutral-200 text-neutral-600"
                  }`}
                >
                  {f.label}
                </button>
              ))}
            </div>
            <div
              ref={streamRef}
              className="stream-box mt-3 h-80 overflow-y-auto rounded-lg bg-neutral-900 p-3 text-[11px] font-mono leading-5"
            >
              {filtered.length === 0 && (
                <p className="text-neutral-500">
                  Olay bekleniyor... (crawler başlatın)
                </p>
              )}
              {filtered.map((e) => (
                <div key={e.id} className="whitespace-nowrap">
                  <span className="text-neutral-500">
                    {e.ts?.substring(11, 19)}
                  </span>{" "}
                  <span
                    className={
                      e.type === "CONTENT_REJECTED" || e.type === "CRAWL_ERROR"
                        ? "text-red-400"
                        : e.type === "INDEX_DONE"
                          ? "text-emerald-400"
                          : e.type === "QUEUE_ADD" || e.type === "DISCOVERY"
                            ? "text-sky-400"
                            : e.type === "ROBOTS_BLOCKED"
                              ? "text-amber-400"
                              : "text-blue-300"
                    }
                  >
                    {e.type}
                  </span>{" "}
                  <span className="text-neutral-300">
                    {formatEventMessage(e)}
                  </span>
                </div>
              ))}
            </div>
          </section>

          {/* Son keşfedilenler / son indekslenenler (spec 59-60) */}
          <div className="grid md:grid-cols-2 gap-6">
            <section className="rounded-xl border border-neutral-200 bg-white p-5">
              <h2 className="font-semibold text-sm">SON KEŞFEDİLENLER</h2>
              <ul className="mt-2 space-y-1 text-xs font-mono">
                {frontier?.recent_discovered.slice(0, 8).map((r) => (
                  <li key={r.url} className="truncate text-neutral-600">
                    <span className="text-neutral-400">
                      {r.ts?.substring(11, 19)}{" "}
                    </span>
                    {r.url}
                    {r.referrer ? (
                      <span
                        className="text-neutral-400"
                        title={`Keşif zinciri: ${r.referrer} → ${r.url}`}
                      >
                        {" "}
                        ← {r.referrer}
                      </span>
                    ) : null}
                  </li>
                )) ?? <li className="text-neutral-400">-</li>}
              </ul>
            </section>
            <section className="rounded-xl border border-neutral-200 bg-white p-5">
              <h2 className="font-semibold text-sm">SON İNDEKSLENENLER</h2>
              <ol className="mt-2 space-y-1 text-xs">
                {recentIndexed?.recent_indexed.slice(0, 8).map((r, i) => (
                  <li key={r.url} className="truncate">
                    <span className="text-neutral-400">{i + 1}. </span>
                    <a
                      href={r.url}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="text-blue-700 hover:underline"
                    >
                      {r.title || r.url}
                    </a>{" "}
                    <span className="text-neutral-400">{r.domain}</span>
                  </li>
                )) ?? <li className="text-neutral-400">-</li>}
              </ol>
            </section>
          </div>

          {/* Reddedilenler (spec 61) */}
          <section className="rounded-xl border border-neutral-200 bg-white p-5">
            <h2 className="font-semibold text-sm">REDDEDİLENLER</h2>
            <div className="mt-2 grid md:grid-cols-2 gap-x-6 text-xs">
              <ul className="space-y-1">
                {rejected?.rejected.slice(0, 6).map((r) => (
                  <li key={r.url} className="truncate font-mono text-neutral-600">
                    <span className="text-red-500">✕ </span>
                    {r.url}{" "}
                    <span className="text-neutral-400">({r.reason})</span>
                  </li>
                ))}
              </ul>
              <ul className="space-y-1">
                {rejected?.robots_blocked.slice(0, 6).map((r) => (
                  <li key={r.url} className="truncate font-mono text-neutral-600">
                    <span className="text-amber-500">robots </span>
                    {r.url}
                  </li>
                ))}
              </ul>
            </div>
          </section>

          {/* Geçmiş taramalar (spec 66) */}
          <section className="rounded-xl border border-neutral-200 bg-white p-5">
            <h2 className="font-semibold text-sm">GEÇMİŞ TARAMALAR</h2>
            <table className="mt-2 w-full text-xs">
              <thead>
                <tr className="text-neutral-400 text-left">
                  <th className="py-1">Sorgu</th>
                  <th>Başlangıç</th>
                  <th>Durum</th>
                  <th className="text-right">Sayfa</th>
                  <th className="text-right">İndeksli</th>
                  <th className="text-right">Disk</th>
                </tr>
              </thead>
              <tbody>
                {history?.history.map((h) => (
                  <tr key={h.crawl_id} className="border-t border-neutral-100">
                    <td className="py-1.5 truncate max-w-40">{h.query}</td>
                    <td className="text-neutral-500">
                      {h.started?.substring(0, 16)}
                    </td>
                    <td>
                      <span className="rounded bg-neutral-100 px-1.5 py-0.5">
                        {h.status}
                      </span>
                    </td>
                    <td className="text-right">{h.pages_crawled}</td>
                    <td className="text-right">{h.pages_indexed}</td>
                    <td className="text-right text-neutral-500">
                      {h.disk_size}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </section>
        </div>

        {/* ============ SAG SUTUN: istatistikler ============ */}
        <div className="space-y-6">
          {/* Canli istatistikler (spec 56) */}
          <section className="rounded-xl border border-neutral-200 bg-white p-5">
            <h2 className="font-semibold text-sm">CANLI İSTATİSTİKLER</h2>
            <dl className="mt-3 grid grid-cols-2 gap-x-4 gap-y-2 text-sm">
              {[
                ["Keşfedilen URL", live?.discovered ?? 0],
                ["Kuyrukta", s?.frontier.pending ?? 0],
                ["Taranan", job?.pages_crawled ?? 0],
                ["İndekslenen", job?.pages_indexed ?? 0],
                ["Başarısız", live?.failed ?? 0],
                ["Reddedilen (binary)", live?.rejected ?? 0],
                ["Kopya (dedupe)", live?.duplicates ?? 0],
                ["Robots engeli", live?.robots_blocked ?? 0],
                ["Düşük ilgi", live?.low_relevance ?? 0],
                ["Aktif istek", live?.in_flight ?? 0],
              ].map(([label, v]) => (
                <div key={label as string}>
                  <dt className="text-xs text-neutral-400">{label}</dt>
                  <dd className="font-semibold tabular-nums">
                    {(v as number).toLocaleString("tr-TR")}
                  </dd>
                </div>
              ))}
            </dl>
            <div className="mt-3 pt-3 border-t border-neutral-100 grid grid-cols-3 gap-2 text-center text-xs">
              <div>
                <div className="text-neutral-400">Sayfa/dk</div>
                <div className="font-semibold">
                  {(live?.pages_per_min ?? 0).toFixed(1)}
                </div>
              </div>
              <div>
                <div className="text-neutral-400">İstek/dk</div>
                <div className="font-semibold">
                  {(live?.requests_per_min ?? 0).toFixed(1)}
                </div>
              </div>
              <div>
                <div className="text-neutral-400">Ort. gecikme</div>
                <div className="font-semibold">
                  {live?.avg_latency_ms ?? 0} ms
                </div>
              </div>
            </div>
            <div className="mt-2 text-xs text-neutral-400">
              İndirilen veri: {humanBytes(live?.bytes_downloaded ?? 0)}
            </div>
          </section>

          {/* Top priority (spec 64) */}
          <section className="rounded-xl border border-neutral-200 bg-white p-5">
            <h2 className="font-semibold text-sm">TOP PRIORITY</h2>
            <ol className="mt-2 space-y-1 text-xs font-mono">
              {frontier?.top_priority.slice(0, 6).map((t, i) => (
                <li key={t.url} className="truncate">
                  <span className="text-neutral-400">{i + 1}. </span>
                  <span className="text-blue-700">{t.url}</span>{" "}
                  <span className="text-neutral-400">
                    ö:{t.priority.toFixed(0)}
                  </span>
                </li>
              )) ?? <li className="text-neutral-400">kuyruk boş</li>}
            </ol>
          </section>

          {/* Disk / RAM / CPU (spec 57) */}
          <section className="rounded-xl border border-neutral-200 bg-white p-5">
            <h2 className="font-semibold text-sm">DISK</h2>
            <dl className="mt-2 space-y-1 text-xs font-mono">
              {[
                ["Tantivy", disk?.disk.tantivy],
                ["SQLite", disk?.disk.sqlite],
                ["Temp", disk?.disk.temp],
                ["Loglar", disk?.disk.logs],
              ].map(([k, v]) => (
                <div key={k as string} className="flex justify-between">
                  <dt className="text-neutral-400">{k}</dt>
                  <dd>{v ?? "-"}</dd>
                </div>
              ))}
            </dl>
            <div className="mt-2 pt-2 border-t border-neutral-100 space-y-1 text-xs font-mono">
              {[
                ["Raw HTML", disk?.disk.raw_html, true],
                ["Images", disk?.disk.images, true],
                ["Video", disk?.disk.video, true],
                ["PDF", disk?.disk.pdf, true],
              ].map(([k, v, zero]) => (
                <div key={k as string} className="flex justify-between">
                  <dt className="text-neutral-400">{k}</dt>
                  <dd
                    className={
                      zero && v === "0.0 B" ? "text-emerald-600" : "text-red-600"
                    }
                  >
                    {v ?? "-"}
                  </dd>
                </div>
              ))}
              <div className="flex justify-between font-semibold pt-1 border-t border-neutral-100">
                <dt>Toplam</dt>
                <dd>{disk?.disk.total ?? "-"}</dd>
              </div>
            </div>
            <h3 className="font-semibold text-sm mt-4">RAM / CPU</h3>
            <div className="mt-1 text-xs space-y-1">
              <div className="flex justify-between">
                <span className="text-neutral-400">RAM</span>
                <span>
                  {disk?.system.ram_used} / {disk?.system.ram_total} (
                  {disk?.system.ram_percent}%)
                </span>
              </div>
              <div className="flex justify-between">
                <span className="text-neutral-400">CPU</span>
                <span>{disk?.system.cpu_percent}%</span>
              </div>
              <div className="flex justify-between">
                <span className="text-neutral-400">API süreci</span>
                <span>
                  {disk?.api_process.api_ram_rss} RAM,{" "}
                  {disk?.api_process.api_cpu_percent}% CPU
                </span>
              </div>
              <div className="flex justify-between">
                <span className="text-neutral-400">Platform</span>
                <span>{disk?.system.platform}</span>
              </div>
            </div>
          </section>

          {/* Aktif domainler (spec 62) */}
          <section className="rounded-xl border border-neutral-200 bg-white p-5">
            <h2 className="font-semibold text-sm">AKTİF DOMAİNLER</h2>
            <ul className="mt-2 space-y-1 text-xs">
              {domains?.domains.slice(0, 10).map((d) => (
                <li key={d.domain} className="flex justify-between">
                  <span className="truncate font-mono">{d.domain}</span>
                  <span className="text-neutral-400 whitespace-nowrap">
                    {d.crawled} sayfa, {d.queued} sırada
                  </span>
                </li>
              )) ?? <li className="text-neutral-400">-</li>}
            </ul>
          </section>
        </div>
      </div>
    </main>
  );
}
