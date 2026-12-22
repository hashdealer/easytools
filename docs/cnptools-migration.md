# Перенос из CnPTools

Источник: https://github.com/hashdealer/CnPTools, коммит `270021e` (клонирован 22.12.2026 в отдельный временный каталог, исходный репозиторий не изменялся).

## Право повторного использования

| Объект | Лицензия | Вывод |
|---|---|---|
| Собственный код CnPTools | MIT, © 2026 CnPTools contributors | Переносить можно. При переносе фрагментов сохранить уведомление MIT (см. `THIRD_PARTY_NOTICES.md`). |
| Лицензия EasyTools | MIT (выбрана владельцем проекта: личный опенсорс-проект) | Совместима с MIT CnPTools. GPL-бинарники распространяются отдельными файлами со своими лицензиями. |
| `Button` из shadcn/ui, Radix Slot, class-variance-authority | MIT | Используем заново через shadcn/ui, без копирования. |
| bgutil-ytdlp-pot-provider (`docker/pot`) | GPL-3.0-only | **Не переносить** (ТЗ §9: не включать серверный PO Token Provider в базовую поставку). |
| yt-dlp | Unlicense (зависимости — свои лицензии) | Поставляется отдельным бинарником, состав фиксируется в `installers/components.lock.json`. |
| FFmpeg со сборками libx264/libx265 | GPL-компоненты | Отдельный бинарник. До публикации проверить распространение GPL и кодеков (ТЗ §9). |
| Код MeTube / 8mb.local | — | В CnPTools не копировался, в EasyTools тоже не используется. |

Код CnPTools написан на Python и Next.js, а EasyTools — на Rust и WXT. Поэтому переносятся алгоритмы, значения, строки и тестовые сценарии; файлы целиком не копируются.

## Таблица переноса функций

| Функция CnPTools | Где в CnPTools | Решение для EasyTools | Куда |
|---|---|---|---|
| Сборка аргументов FFmpeg: original/remux/CRF/target, scale без увеличения, FPS, 9:16 crop/letterbox, trim, mute | `apps/api/cnptools/media.py::encode_args` | **Перенести логику** в типизированный построитель на Rust. Резерв контейнера 5 % из CnPTools сохранить как начальное значение. | `crates/media/src/ffmpeg.rs` (этап 2) |
| Двухпроходный target size, вычет аудиобитрейта, минимальный видеобитрейт | `media.py` | Перенести. Добавить то, что требует ТЗ: проверка факта, одна коррекция битрейта, расчёт допустимого минимума. | `crates/media` (этап 2) |
| Совместимость контейнер ↔ кодек, проверка trim | `schemas.py::Options.compatible` | Перенести в схему протокола и в Rust-валидацию, с предложением исправления. | `packages/protocol`, `crates/media` |
| ffprobe с `-protocol_whitelist file,pipe`, `-format_whitelist`, `-max_alloc` | `media.py::probe` | Перенести (ТЗ §9: ограничить протоколы FFmpeg). Убрать лимиты 4K и длительности сервера. | `crates/media/src/ffprobe.rs` (этап 2) |
| Разбор прогресса `-progress pipe:1` по `out_time_us` | `media.py::encode` | Перенести, проходы показывать отдельно. | `crates/media` |
| Безопасное имя файла: NFC, управляющие символы, `/\:*?"<>\|`, 160 байт, зарезервированные имена Windows | `names.py::safe_name` + `tests/test_names.py` | **Перенести вместе с тестами** (AT10). | `crates/engine/src/names.rs` |
| Коды ошибок yt-dlp (login/format/unavailable/geo) и русские тексты | `extractor.py::error_code`, `media_errors.py`, `web/src/lib/i18n.ts` | Перенести коды и тексты, сделав формулировки нейтральными («сервер» → «ваш компьютер»). | `crates/engine/src/errors.rs`, словари расширения |
| Тихий логгер yt-dlp, отказ от live/DRM/плейлистов | `extractor.py` | Перенести поведение (Live/DRM/playlist отключены в 1.0). | `crates/media/src/ytdlp.rs` (этап 2) |
| Проверка приватных и служебных адресов (loopback, RFC1918, link-local, metadata, CGNAT, mapped IPv6, смешанные DNS-ответы) | `security.py::public_addresses` + тесты | **Перенести вместе с тестами.** | `crates/engine/src/netguard.rs` |
| Egress-прокси на 127.0.0.1 | `egress.py` | **Не переносить**: ТЗ запрещает слушающие порты. Фильтр делается в собственном резолвере загрузчика и проверкой перенаправлений. Остаточный риск для aria2c и yt-dlp описан в STATUS.md. | — |
| Остановка группы процессов при отмене | `media.py::stop_process` | Перенести идею: группа процессов на Unix, Job Object на Windows. | `crates/engine/src/proc.rs` |
| Очередь: состояния, восстановление после рестарта (`RESTART_INTERRUPTED`) | `runtime.py`, `db.py` | Переработать под SQLite и набор состояний ТЗ §8 (`interrupted`, продолжение загрузки). | `crates/engine/src/{db,queue}.rs` |
| Темы Black & Gold / Blue & White (палитра) | `web/src/app/globals.css` | Перенести значения цветов. | `apps/extension/assets/theme.css` |
| Русские статусы задач | `web/src/lib/i18n.ts` | Перенести в словарь. | `apps/extension/lib/i18n/ru.ts` |
| Пресеты Discord (размеры файлов) | `workshop.tsx` | Перенести как пресеты целевого размера (этап 2–3). | Конвертер |
| Discord OAuth, роли, admin, ban, HMAC BFF, сессии | `auth.py`, `security.py`, `admin.tsx` | **Не переносить** (ТЗ §1). | — |
| Upload/download grants, TTL 60 мин, лимит 1 GiB, eviction | `runtime.py`, `main.py` | **Не переносить** (ТЗ §7: убрать лимит и автоудаление). Резерв диска до запуска сохранить. | — |
| PostgreSQL, Alembic, Docker, Railway, nginx | — | **Не переносить** (ТЗ §1). | — |
| PO Token Provider | `pot.py`, `docker/pot` | **Не переносить** (ТЗ §9). | — |
| Тесты реальных конвертаций (сгенерированное тестовое видео) | `tests/test_api.py` | Перенести подход: тестовые медиа генерировать FFmpeg (`testsrc`, `sine`), без внешних файлов. | `tests/` (этап 2) |
