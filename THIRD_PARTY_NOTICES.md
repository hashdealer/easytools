# Сторонние компоненты и уведомления

Собственный код EasyTools распространяется по лицензии MIT (см. `LICENSE`). Лицензия проекта не меняет лицензии сторонних компонентов.

## CnPTools

Часть алгоритмов, значений, строк и тестовых сценариев перенесена из CnPTools (https://github.com/hashdealer/CnPTools, коммит 270021e). Подробности переноса — в `docs/cnptools-migration.md`.

```
MIT License
Copyright (c) 2026 CnPTools contributors
```

Полный текст лицензии совпадает с текстом в `LICENSE`.

## Поставляемые исполняемые компоненты

Пакет EasyTools Engine включает отдельные программы. Они запускаются как самостоятельные процессы, с кодом EasyTools не связываются и сохраняют собственные лицензии. Точные версии, адреса загрузки и SHA-256 для каждой платформы зафиксированы в `scripts/release/tools.json`.

| Программа | Лицензия | Исходный код |
|---|---|---|
| yt-dlp 2026.12.12 | Unlicense (сборки PyInstaller включают Python и зависимости под их лицензиями) | https://github.com/yt-dlp/yt-dlp |
| Deno 2.9.10 | MIT | https://github.com/denoland/deno |
| FFmpeg / FFprobe 9.1 (Windows, Linux; сборки BtbN, вариант GPL) | GPL-3.0-or-later (включает x264, x265 и др.) | https://ffmpeg.org, https://github.com/BtbN/FFmpeg-Builds |
| FFmpeg / FFprobe 6.0 (macOS; eugeneware/ffmpeg-static) | GPL-3.0-or-later | https://ffmpeg.org, https://github.com/eugeneware/ffmpeg-static |
| aria2 1.37.0 | GPL-2.0-or-later с исключением OpenSSL | https://github.com/aria2/aria2 (для macOS собирается из этого исходного кода скриптом `scripts/release/build-aria2-macos.sh`) |

Исходный код GPL-программ в точности тех версий, что входят в пакет, доступен по ссылкам выше (теги и сборки указаны в `tools.json`). До первого публичного релиза: проверить условия распространения кодеков в GPL-сборках FFmpeg для стран, где действуют патенты (ТЗ §9).
