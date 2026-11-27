# Atilla Arama - tum sistemleri durdur
$ErrorActionPreference = "SilentlyContinue"

# Oncelikle graceful STOP isaretle (crawler index + frontier kaydeder)
try {
    $body = [System.Text.Encoding]::UTF8.GetBytes('{"x":1}')
    Invoke-WebRequest -UseBasicParsing -Uri "http://127.0.0.1:8000/api/crawl/stop" `
        -Method POST -ContentType "application/json" -Body $body -TimeoutSec 5 | Out-Null
    Write-Host "Crawler'a STOP sinyali gonderildi (graceful kapanis)." -ForegroundColor Yellow
    Start-Sleep -Seconds 3
} catch {
    Write-Host "API zaten kapali olabilir." -ForegroundColor DarkGray
}

# Surecleri kapat
Get-Process | Where-Object {
    $_.ProcessName -eq "atilla-search" -or
    ($_.ProcessName -eq "node" -and $_.Path -like "*atilla-search*") -or
    ($_.ProcessName -eq "python" -and $_.Path -like "*atilla-search*")
} | Stop-Process -Force

Write-Host "Tum Atilla Arama surecleri kapatildi." -ForegroundColor Green
