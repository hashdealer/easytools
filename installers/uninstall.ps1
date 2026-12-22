# Remove EasyTools Engine (Windows) for the current user.
#
#   iex ([Text.Encoding]::UTF8.GetString((iwr -useb https://github.com/<repo>/releases/latest/download/uninstall.ps1).RawContentStream.ToArray()))
#   Also delete history and settings: run  $env:EASYTOOLS_PURGE = '1'  first.
#
# Removes the browser registrations (HKCU) and the program files. History and settings are
# kept unless -Purge is given. Downloaded files (Downloads\EasyTools) are never touched.

function Uninstall-EasyTools([bool]$purge) {
    $ErrorActionPreference = 'Stop'
    $data = Join-Path $env:LOCALAPPDATA 'EasyTools'
    $app = Join-Path $data 'app'
    Write-Host 'Удаление EasyTools Engine'

    $procs = @(Get-Process easytools-engine, easytools-host -ErrorAction SilentlyContinue |
        Where-Object { try { $_.Path -like "$app\*" } catch { $false } })
    if ($procs.Count -gt 0) {
        Write-Host '  - Останавливаем движок (незавершённые задачи будут прерваны)...'
        $procs | Stop-Process -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 500
    }

    Write-Host '  - Отключаем от браузеров...'
    $hostExe = "$app\bin\easytools-host.exe"
    $ok = $false
    if (Test-Path $hostExe) { & $hostExe --unregister | Out-Null; $ok = ($LASTEXITCODE -eq 0) }
    if (-not $ok) {
        foreach ($k in 'Google\Chrome', 'Chromium', 'Microsoft\Edge', 'BraveSoftware\Brave-Browser', 'Yandex\YandexBrowser', 'Mozilla') {
            Remove-Item -Path "HKCU:\Software\$k\NativeMessagingHosts\app.easytools.engine" -Recurse -Force -ErrorAction SilentlyContinue
        }
    }

    Write-Host '  - Удаляем программу...'
    Remove-Item -LiteralPath $app -Recurse -Force -ErrorAction SilentlyContinue
    if ($purge) {
        Write-Host '  - Удаляем историю и настройки...'
        Remove-Item -LiteralPath $data -Recurse -Force -ErrorAction SilentlyContinue
    }
    Write-Host ''
    Write-Host 'Готово. EasyTools Engine удалён.'
    if (-not $purge) { Write-Host "История и настройки сохранены в $data (чтобы удалить и их, выполните команду ещё раз после `$env:EASYTOOLS_PURGE = '1')." }
    Write-Host 'Скачанные файлы не затронуты. Расширение удаляется в настройках браузера.'
}

$purgeAll = $env:EASYTOOLS_PURGE -eq '1'
try { Uninstall-EasyTools $purgeAll } catch { Write-Host "Ошибка: $_" -ForegroundColor Red }
