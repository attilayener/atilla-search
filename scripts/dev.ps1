# Atilla Arama - tum sistemleri baslat (Windows 11 / PowerShell)
# Kullanim: .\scripts\dev.ps1
# Durdurma: CTRL+C (her surecte graceful shutdown tetiklenir)

$ErrorActionPreference = "SilentlyContinue"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

Write-Host "=== ATILLA ARAMA gelistirme modu ===" -ForegroundColor Cyan

# 1) Rust daemon (crawler + Tantivy search): http://127.0.0.1:8900
Write-Host "[1/3] Rust daemon baslatiliyor (port 8900)..." -ForegroundColor Yellow
$daemon = Start-Process -FilePath ".\target\release\atilla-search.exe" `
    -ArgumentList "serve" -PassThru -WorkingDirectory $root
Start-Sleep -Seconds 2

# 2) FastAPI: http://127.0.0.1:8000
Write-Host "[2/3] FastAPI baslatiliyor (port 8000)..." -ForegroundColor Yellow
$api = Start-Process -FilePath ".\.venv\Scripts\python.exe" `
    -ArgumentList "-m", "uvicorn", "api.main:app", "--host", "127.0.0.1", "--port", "8000" `
    -PassThru -WorkingDirectory $root
Start-Sleep -Seconds 2

# 3) Next.js frontend: http://localhost:3000
Write-Host "[3/3] Next.js baslatiliyor (port 3000)..." -ForegroundColor Yellow
$frontend = Start-Process -FilePath "npm" -ArgumentList "run", "dev" `
    -PassThru -WorkingDirectory "$root\frontend"

Write-Host ""
Write-Host "=== Hazir ===" -ForegroundColor Green
Write-Host "  Arama UI        : http://localhost:3000"
Write-Host "  Yonetim paneli  : http://localhost:3000/dashboard"
Write-Host "  Canli akis (SSE): http://127.0.0.1:8000/api/events/stream"
Write-Host "  FastAPI         : http://127.0.0.1:8000/docs"
Write-Host "  Rust daemon     : http://127.0.0.1:8900/health"
Write-Host ""
Write-Host "Durdurmak icin: .\scripts\stop.ps1  (veya gorevleri elle kapatin)"
Write-Host ""

# Surecler kapanana kadar bekle (CTRL+C hepsini oldurmeyebilir;
# stop.ps1 kullanin)
Wait-Process -Id $daemon.Id, $api.Id, $frontend.Id
