"use client";

/** Atilla Arama frontend API istemcisi. */

export const API_BASE =
  process.env.NEXT_PUBLIC_API_URL ?? "http://localhost:8000";

export interface Interpretation {
  intent: string;
  topic: string[];
  country: string | null;
  region: string | null;
  city: string | null;
  site_type: string[];
  language: string;
  tld_filter: string[];
  scope: string;
  geo_required: boolean;
  clarification: string | null;
  matched_location: string | null;
}

export interface InterpretResponse {
  query: string;
  interpreted_query: Interpretation;
  strategy: Record<string, unknown>;
}

export interface SearchResultItem {
  title: string;
  url: string;
  snippet: string;
  score: number;
  domain: string;
  site_type: string | null;
  city: string | null;
  crawl_date: number | null;
}

export interface SearchResponse {
  query: string;
  interpreted_query: Interpretation;
  total: number;
  page: number;
  page_size: number;
  took_ms: number;
  results: SearchResultItem[];
  error?: string;
}

export interface CrawlStatus {
  control: { desired: string; actual: string; updated_at: number };
  job: {
    crawl_id: string;
    query: string;
    status: string;
    max_pages: number;
    pages_crawled: number;
    pages_indexed: number;
    discovered_urls: number;
    started_at: number | null;
    ended_at: number | null;
  } | null;
  live_stats: LiveStats | null;
  frontier: Record<string, number>;
  resumable: { crawl_id: string; query: string; message: string } | null;
  daemon_alive: boolean;
}

export interface LiveStats {
  crawl_id: string;
  pages_crawled: number;
  pages_indexed: number;
  failed: number;
  rejected: number;
  duplicates: number;
  robots_blocked: number;
  low_relevance: number;
  discovered: number;
  requests: number;
  bytes_downloaded: number;
  in_flight: number;
  avg_latency_ms: number;
  pages_per_min: number;
  requests_per_min: number;
  elapsed_secs: number;
  current: {
    url: string;
    domain: string;
    http_status: number | null;
    content_type: string | null;
    response_bytes: number | null;
    depth: number | null;
    priority: number | null;
    relevance_score: number | null;
  };
}

export async function apiGet<T>(path: string): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, { cache: "no-store" });
  if (!res.ok) throw new Error(`API ${res.status}: ${path}`);
  return res.json() as Promise<T>;
}

export async function apiPost<T>(path: string, body: unknown): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, {
    method: "POST",
    headers: { "Content-Type": "application/json; charset=utf-8" },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw new Error(`API ${res.status}: ${path}`);
  return res.json() as Promise<T>;
}

export function humanBytes(n: number | null | undefined): string {
  if (n == null) return "-";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v >= 100 || i === 0 ? 0 : 1)} ${units[i]}`;
}

export function formatEventMessage(ev: {
  type: string;
  url?: string;
  domain?: string;
  data?: Record<string, unknown>;
}): string {
  const d = ev.data ?? {};
  const msg = (d.message as string) ?? "";
  switch (ev.type) {
    case "CRAWL_START":
      return ev.url ? ev.url : msg || "crawl basladi";
    case "CONTENT_ACCEPTED":
    case "CRAWL_SUCCESS":
      return `${ev.url ?? ""} ${d.status_code ? `HTTP ${d.status_code}` : ""} ${
        d.content_type ?? ""
      }`.trim();
    case "CONTENT_REJECTED":
      return `${d.reason ?? "reddedildi"} ${d.url ?? ev.url ?? ""}`.trim();
    case "ROBOTS_BLOCKED":
      return `${ev.url ?? ""} (robots.txt)`;
    case "INDEX_DONE":
      return `#${d.doc_id ?? "?"} ${d.title ?? ""}`.trim();
    case "QUEUE_ADD":
      return `+${d.count ?? 0} URL ${d.source ? `(${d.source})` : ""}`.trim();
    case "RELEVANCE_CALCULATED":
      return `puan: ${d.score ?? "?"}`;
    case "DISCOVERY":
      return msg;
    default:
      return msg || ev.url || ev.type;
  }
}
