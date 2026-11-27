"""Rust daemon (http://127.0.0.1:8900) ile iletisim: /search proxy'si."""

from __future__ import annotations

from typing import Any

import httpx

from .query_engine import fold, tokenize, is_stopword


class DaemonNotRunning(Exception):
    pass


class SearchClient:
    def __init__(self, base_url: str = "http://127.0.0.1:8900", timeout: float = 15.0):
        self.base_url = base_url.rstrip("/")
        self.timeout = timeout

    async def health(self) -> bool:
        try:
            async with httpx.AsyncClient(timeout=3.0) as client:
                resp = await client.get(f"{self.base_url}/health")
                return resp.status_code == 200
        except httpx.HTTPError:
            return False

    async def search(self, request: dict[str, Any]) -> dict[str, Any]:
        try:
            async with httpx.AsyncClient(timeout=self.timeout) as client:
                resp = await client.post(f"{self.base_url}/search", json=request)
                resp.raise_for_status()
                return resp.json()
        except httpx.ConnectError as e:
            raise DaemonNotRunning(
                "Rust daemon calismiyor. Once 'cargo run --release -- serve' "
                "veya scripts/dev.ps1 calistirin."
            ) from e
        except httpx.HTTPError as e:
            raise DaemonNotRunning(f"daemon hatasi: {e}") from e


def build_search_request(
    interpretation: dict, query: str, page: int = 1, page_size: int = 10,
    strict_location: bool = False,
) -> dict[str, Any]:
    """Yorumlanmis sorguyu Rust daemon /search istegine cevirir.

    Arama terimleri: konu terimleri + (yerel kapsamda) konum terimleri.
    Konum/site-turu/servis boost'u Rust tarafinda uygulanir.
    """
    terms: list[str] = []
    for t in interpretation.get("topic", []):
        f = fold(t)
        if f and f not in terms:
            terms.append(f)
    scope = interpretation.get("scope", "GLOBAL")
    if scope in ("LOCAL", "TOPICAL") and interpretation.get("city"):
        terms.append(fold(interpretation["city"]))

    if not terms:
        # yedek: ham sorgudan stopword temizligi
        terms = [t for t in tokenize(query) if not is_stopword(t)][:8]

    return {
        "terms": terms[:10],
        "phrases": [],
        "city": interpretation.get("city"),
        "region": interpretation.get("region"),
        "country": interpretation.get("country"),
        "site_types": interpretation.get("site_type", []),
        "language": interpretation.get("language", "auto"),
        "domain": None,
        "tld": (interpretation.get("tld_filter") or [None])[0],
        "location_strict": strict_location,
        "page": page,
        "page_size": page_size,
        "max_per_domain": 2,
    }
