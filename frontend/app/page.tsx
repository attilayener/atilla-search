"use client";

import { useRouter } from "next/navigation";
import { useState } from "react";
import {
  API_BASE,
  InterpretResponse,
  apiPost,
} from "../lib/api";

interface Advanced {
  scope: string;
  city: string;
  country: string;
  tld: string;
  language: string;
  site_type: string[];
  max_pages: number;
  max_depth: number;
}

const EMPTY_ADVANCED: Advanced = {
  scope: "",
  city: "",
  country: "",
  tld: "",
  language: "auto",
  site_type: [],
  max_pages: 1000,
  max_depth: 3,
};

const SITE_TYPES = [
  "business",
  "restaurant",
  "hotel",
  "personal",
  "portfolio",
  "blog",
  "news",
  "documentation",
  "education",
  "government",
  "forum",
  "ecommerce",
];

export default function HomePage() {
  const router = useRouter();
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(false);
  const [starting, setStarting] = useState(false);
  const [interpretation, setInterpretation] =
    useState<InterpretResponse | null>(null);
  const [advanced, setAdvanced] = useState<Advanced>(EMPTY_ADVANCED);
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function handleSearch() {
    if (!query.trim()) return;
    setLoading(true);
    setError(null);
    setInterpretation(null);
    try {
      const r = await apiPost<InterpretResponse>("/api/query/interpret", {
        q: query,
      });
      setInterpretation(r);
    } catch (e) {
      setError(`Sorgu analiz edilemedi: ${String(e)}`);
    } finally {
      setLoading(false);
    }
  }

  async function handleStart() {
    if (!query.trim()) return;
    setStarting(true);
    setError(null);
    try {
      await apiPost("/api/crawl/start", {
        q: query,
        advanced: {
          city: advanced.city || undefined,
          country: advanced.country || undefined,
          scope: advanced.scope || undefined,
          language: advanced.language || undefined,
          tld: advanced.tld ? [advanced.tld] : [],
          site_type: advanced.site_type.length ? advanced.site_type : undefined,
          max_pages: advanced.max_pages,
          max_depth: advanced.max_depth,
        },
      });
      router.push(`/results?q=${encodeURIComponent(query)}`);
    } catch (e) {
      setError(`Crawl baslatilamadi: ${String(e)}`);
      setStarting(false);
    }
  }

  function toggleSiteType(t: string) {
    setAdvanced((a) => ({
      ...a,
      site_type: a.site_type.includes(t)
        ? a.site_type.filter((x) => x !== t)
        : [...a.site_type, t],
    }));
  }

  const i = interpretation?.interpreted_query;

  return (
    <main className="flex min-h-screen flex-col items-center justify-center px-4 bg-gradient-to-b from-white to-neutral-50">
      <div className="w-full max-w-2xl flex flex-col items-center gap-8">
        <div className="text-center">
          <h1 className="text-5xl font-bold tracking-tight text-blue-700">
            ATİLLA ARAMA
          </h1>
          <p className="mt-2 text-sm text-neutral-500">
            Ne aramak istiyorsunuz?
          </p>
        </div>

        {/* Arama kutusu */}
        <div className="w-full flex gap-2">
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && handleSearch()}
            placeholder="Samsun'daki dönerciler"
            className="flex-1 rounded-full border border-neutral-300 px-5 py-3 text-lg shadow-sm focus:border-blue-500 focus:outline-none focus:ring-2 focus:ring-blue-200"
            autoFocus
          />
          <button
            onClick={handleSearch}
            disabled={loading || !query.trim()}
            className="rounded-full bg-blue-600 px-6 py-3 text-white font-medium shadow-sm hover:bg-blue-700 disabled:opacity-40"
          >
            {loading ? "..." : "Ara"}
          </button>
        </div>

        {error && (
          <div className="w-full rounded-lg border border-red-300 bg-red-50 px-4 py-3 text-sm text-red-700">
            {error}
          </div>
        )}

        {/* Belirsiz sorgu: tek soru (spec 16) */}
        {i?.clarification && (
          <div className="w-full rounded-lg border border-amber-300 bg-amber-50 px-4 py-4 text-sm">
            <p className="font-medium text-amber-800">{i.clarification}</p>
            <div className="mt-3 flex gap-2 flex-wrap">
              <button
                className="rounded border border-amber-400 bg-white px-3 py-1.5 hover:bg-amber-100"
                onClick={() => {
                  setAdvanced((a) => ({ ...a, scope: "GLOBAL" }));
                  setInterpretation({
                    ...interpretation!,
                    interpreted_query: { ...i, clarification: null },
                  });
                }}
              >
                Tüm web
              </button>
              <button
                className="rounded border border-amber-400 bg-white px-3 py-1.5 hover:bg-amber-100"
                onClick={() => setShowAdvanced(true)}
              >
                Ülke / Şehir belirle
              </button>
            </div>
          </div>
        )}

        {/* Akıllı açılış ekranı (spec 15) */}
        {i && !i.clarification && (
          <div className="w-full rounded-xl border border-neutral-200 bg-white shadow-sm p-5 text-sm">
            <p className="text-neutral-500">Sorgu:</p>
            <p className="font-medium text-base mb-3">{query}</p>

            <dl className="grid grid-cols-[130px_1fr] gap-y-1.5 gap-x-3">
              <dt className="text-neutral-500">Algılanan kapsam:</dt>
              <dd className="font-medium">
                {i.country ?? "Tüm web"}
                {i.city ? ` → ${i.city}` : i.region ? ` → ${i.region}` : ""}
              </dd>

              <dt className="text-neutral-500">Konu:</dt>
              <dd>
                {i.topic.length
                  ? i.topic.join(" / ")
                  : "(genel)"}
              </dd>

              <dt className="text-neutral-500">Site türü:</dt>
              <dd>
                {i.site_type.length
                  ? i.site_type
                      .map((t) =>
                        t === "business"
                          ? "İşletme"
                          : t === "restaurant"
                            ? "Restoran"
                            : t,
                      )
                      .join(", ")
                  : "Tümü"}
              </dd>

              <dt className="text-neutral-500">Dil:</dt>
              <dd>
                {i.language === "tr"
                  ? "Türkçe"
                  : i.language === "de"
                    ? "Almanca"
                    : i.language === "en"
                      ? "İngilizce"
                      : "Otomatik"}
              </dd>

              <dt className="text-neutral-500">Domain uzantısı:</dt>
              <dd>Tümü</dd>

              <dt className="text-neutral-500">Maksimum tarama:</dt>
              <dd>{advanced.max_pages.toLocaleString("tr-TR")} sayfa</dd>
            </dl>

            <div className="mt-4 flex gap-2">
              <button
                onClick={handleStart}
                disabled={starting}
                className="rounded-lg bg-blue-600 px-5 py-2 font-medium text-white hover:bg-blue-700 disabled:opacity-40"
              >
                {starting ? "Başlatılıyor..." : "BAŞLAT"}
              </button>
              <button
                onClick={() => setShowAdvanced((s) => !s)}
                className="rounded-lg border border-neutral-300 px-5 py-2 hover:bg-neutral-50"
              >
                GELİŞMİŞ AYARLAR
              </button>
              <a
                href="/dashboard"
                className="rounded-lg px-3 py-2 text-neutral-500 hover:text-neutral-800 self-center text-xs"
              >
                Yönetim paneli →
              </a>
            </div>
          </div>
        )}

        {/* Gelişmiş ayarlar (spec 17) */}
        {showAdvanced && (
          <div className="w-full rounded-xl border border-neutral-200 bg-neutral-50 p-5 text-sm space-y-4">
            <h2 className="font-semibold">Gelişmiş Ayarlar</h2>

            <div className="grid grid-cols-2 gap-4 md:grid-cols-3">
              <label className="flex flex-col gap-1">
                <span className="text-neutral-500">Kapsam</span>
                <select
                  value={advanced.scope}
                  onChange={(e) =>
                    setAdvanced((a) => ({ ...a, scope: e.target.value }))
                  }
                  className="rounded border border-neutral-300 px-2 py-1.5 bg-white"
                >
                  <option value="">Otomatik</option>
                  <option value="GLOBAL">Tüm web</option>
                  <option value="LOCAL">Yerel (şehir/bölge)</option>
                  <option value="TOPICAL">Konusal</option>
                </select>
              </label>

              <label className="flex flex-col gap-1">
                <span className="text-neutral-500">Şehir</span>
                <input
                  value={advanced.city}
                  onChange={(e) =>
                    setAdvanced((a) => ({ ...a, city: e.target.value }))
                  }
                  placeholder="Samsun"
                  className="rounded border border-neutral-300 px-2 py-1.5 bg-white"
                />
              </label>

              <label className="flex flex-col gap-1">
                <span className="text-neutral-500">Domain uzantısı</span>
                <select
                  value={advanced.tld}
                  onChange={(e) =>
                    setAdvanced((a) => ({ ...a, tld: e.target.value }))
                  }
                  className="rounded border border-neutral-300 px-2 py-1.5 bg-white"
                >
                  <option value="">Tümü</option>
                  <option value=".tr">.tr</option>
                  <option value=".com.tr">.com.tr</option>
                  <option value=".de">.de</option>
                  <option value=".com">.com</option>
                  <option value=".org">.org</option>
                </select>
              </label>

              <label className="flex flex-col gap-1">
                <span className="text-neutral-500">Dil</span>
                <select
                  value={advanced.language}
                  onChange={(e) =>
                    setAdvanced((a) => ({ ...a, language: e.target.value }))
                  }
                  className="rounded border border-neutral-300 px-2 py-1.5 bg-white"
                >
                  <option value="auto">Otomatik</option>
                  <option value="tr">Türkçe</option>
                  <option value="en">İngilizce</option>
                  <option value="de">Almanca</option>
                </select>
              </label>

              <label className="flex flex-col gap-1">
                <span className="text-neutral-500">Maksimum sayfa</span>
                <select
                  value={advanced.max_pages}
                  onChange={(e) =>
                    setAdvanced((a) => ({
                      ...a,
                      max_pages: Number(e.target.value),
                    }))
                  }
                  className="rounded border border-neutral-300 px-2 py-1.5 bg-white"
                >
                  {[100, 1000, 10000, 100000].map((n) => (
                    <option key={n} value={n}>
                      {n.toLocaleString("tr-TR")}
                    </option>
                  ))}
                </select>
              </label>

              <label className="flex flex-col gap-1">
                <span className="text-neutral-500">Crawl derinliği</span>
                <select
                  value={advanced.max_depth}
                  onChange={(e) =>
                    setAdvanced((a) => ({
                      ...a,
                      max_depth: Number(e.target.value),
                    }))
                  }
                  className="rounded border border-neutral-300 px-2 py-1.5 bg-white"
                >
                  {[1, 2, 3, 5, 10].map((n) => (
                    <option key={n} value={n}>
                      {n}
                    </option>
                  ))}
                </select>
              </label>
            </div>

            <div>
              <span className="text-neutral-500">Site türü:</span>
              <div className="mt-1.5 flex flex-wrap gap-1.5">
                {SITE_TYPES.map((t) => (
                  <button
                    key={t}
                    onClick={() => toggleSiteType(t)}
                    className={`rounded-full border px-3 py-1 text-xs ${
                      advanced.site_type.includes(t)
                        ? "border-blue-500 bg-blue-50 text-blue-700"
                        : "border-neutral-300 bg-white hover:bg-neutral-100"
                    }`}
                  >
                    {t}
                  </button>
                ))}
              </div>
            </div>

            <p className="text-xs text-neutral-400">
              API: {API_BASE}
            </p>
          </div>
        )}
      </div>
    </main>
  );
}
