"""Sistem istatistikleri: gercek disk / RAM / CPU olcumleri (psutil).

Disk kullanimi data dizini uzerinden olculur; ham HTML / medya dosyasi
taramasi da burada yapilir (spec 79 dogrulamasi icin).
"""

from __future__ import annotations

import os
import platform
from pathlib import Path

import psutil

FORBIDDEN_EXTENSIONS = {
    "html", "htm", "jpg", "jpeg", "png", "gif", "webp", "mp4", "webm",
    "mp3", "wav", "pdf", "zip", "rar", "7z",
}


def dir_size(path: Path) -> int:
    total = 0
    for dirpath, _dirnames, filenames in os.walk(path):
        for f in filenames:
            try:
                total += os.path.getsize(os.path.join(dirpath, f))
            except OSError:
                pass
    return total


def human(n: float) -> str:
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if n < 1024:
            return f"{n:.1f} {unit}"
        n /= 1024
    return f"{n:.1f} PB"


def scan_forbidden_files(path: Path) -> list[dict]:
    """Data dizininde ham HTML / medya dosyalarini arar (bulunmamali!)."""
    found: list[dict] = []
    for dirpath, _dirnames, filenames in os.walk(path):
        for f in filenames:
            ext = f.rsplit(".", 1)[-1].lower() if "." in f else ""
            if ext in FORBIDDEN_EXTENSIONS:
                full = os.path.join(dirpath, f)
                try:
                    size = os.path.getsize(full)
                except OSError:
                    size = 0
                found.append({"file": full, "size": size, "ext": ext})
    return found


def disk_usage(data_dir: Path) -> dict:
    """Spec 57/81: Tantivy, SQLite, Temp, Raw HTML, Images, Video, PDF, Total."""
    index_dir = data_dir / "index"
    sqlite_files = list(data_dir.glob("atilla.sqlite*")) + list(data_dir.glob("atilla.sqlite-*"))
    temp_dir = data_dir / "temp"
    log_dir = data_dir / "logs"

    sqlite_size = sum(f.stat().st_size for f in sqlite_files if f.is_file())
    index_size = dir_size(index_dir) if index_dir.exists() else 0
    temp_size = dir_size(temp_dir) if temp_dir.exists() else 0
    log_size = dir_size(log_dir) if log_dir.exists() else 0
    forbidden = scan_forbidden_files(data_dir)

    media_bytes = {"raw_html": 0, "images": 0, "video": 0, "pdf": 0, "other": 0}
    for f in forbidden:
        ext = f["ext"]
        if ext in ("html", "htm"):
            media_bytes["raw_html"] += f["size"]
        elif ext in ("jpg", "jpeg", "png", "gif", "webp"):
            media_bytes["images"] += f["size"]
        elif ext in ("mp4", "webm"):
            media_bytes["video"] += f["size"]
        elif ext == "pdf":
            media_bytes["pdf"] += f["size"]
        else:
            media_bytes["other"] += f["size"]

    total = sqlite_size + index_size + temp_size + log_size
    return {
        "tantivy_bytes": index_size,
        "tantivy": human(index_size),
        "sqlite_bytes": sqlite_size,
        "sqlite": human(sqlite_size),
        "temp_bytes": temp_size,
        "temp": human(temp_size),
        "logs_bytes": log_size,
        "logs": human(log_size),
        "raw_html_bytes": media_bytes["raw_html"],
        "raw_html": human(media_bytes["raw_html"]),
        "images_bytes": media_bytes["images"],
        "images": human(media_bytes["images"]),
        "video_bytes": media_bytes["video"],
        "video": human(media_bytes["video"]),
        "pdf_bytes": media_bytes["pdf"],
        "pdf": human(media_bytes["pdf"]),
        "total_bytes": total,
        "total": human(total),
        "forbidden_files": forbidden,
        "raw_html_is_zero": media_bytes["raw_html"] == 0,
    }


_process = psutil.Process(os.getpid())


def system_stats() -> dict:
    vm = psutil.virtual_memory()
    swap = psutil.swap_memory()
    cpu = psutil.cpu_percent(interval=None)
    try:
        load1, _load5, _load15 = psutil.getloadavg()
    except (AttributeError, OSError):
        load1 = None
    return {
        "cpu_percent": cpu,
        "cpu_count": psutil.cpu_count(logical=True),
        "ram_used_bytes": vm.used,
        "ram_used": human(vm.used),
        "ram_total_bytes": vm.total,
        "ram_total": human(vm.total),
        "ram_percent": vm.percent,
        "swap_used": human(swap.used),
        "load_avg_1": load1,
        "platform": f"{platform.system()} {platform.release()}",
        "python": platform.python_version(),
    }


def api_process_stats() -> dict:
    """FastAPI sureci kendi RAM/CPU kullanimi (dashboard'in kendisi
    crawler kadar kaynak tuketmemeli - spec 82)."""
    with _process.oneshot():
        return {
            "api_ram_rss": human(_process.memory_info().rss),
            "api_cpu_percent": _process.cpu_percent(interval=None),
            "api_threads": _process.num_threads(),
        }
