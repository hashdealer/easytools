# Разработка EasyTools

## Требования

Rust stable (1.85+, edition 2024), Node.js 22, pnpm 10+, aria2c в PATH (для debug-сборки). На этапе 2 понадобятся yt-dlp, FFmpeg/FFprobe и Deno.

## Сборка

```sh
pnpm install
cargo build --workspace            # host, engine, тестовый стенд (debug)
pnpm ext:build                     # apps/extension/dist/chrome-mv3 и firefox-mv3
```

Release-сборка расширения для магазинов: `EASYTOOLS_CHANNEL=release pnpm ext:build`. Release-хост: `EASYTOOLS_CHROMIUM_IDS=<id1>,<id2> cargo build --release -p easytools-host -p easytools-engine`.

## Подключение к браузеру (dev)

Тот же путь, что у пользователя, но пакет собирается из рабочей копии:

```sh
cargo build -p easytools-engine -p easytools-host
node scripts/release/local-install.mjs     # = команда на странице установки dev-сборки
```

Скрипт собирает пакет из `target/debug` и инструментов из PATH, подписывает его временным ключом и запускает настоящий `installers/install.sh` (`install.ps1` на Windows). Движок встаёт в `<каталог данных>/app` и регистрируется во всех установленных браузерах. Удаление: `sh installers/uninstall.sh`.

Затем загрузите расширение:

- Chrome / Chromium / Edge / Brave / Vivaldi: `chrome://extensions` → режим разработчика → «Загрузить распакованное» → `apps/extension/dist/chrome-mv3`. ID будет `clhbfjjfgmmaalichhjoflkjhddpibdc` (закреплён публичным ключом в `keys/`).
- Firefox: `about:debugging` → «Этот Firefox» → «Загрузить временное дополнение» → `apps/extension/dist/firefox-mv3/manifest.json` (ID `easytools-dev@easytools.app`).

`installers/dev/register.mjs` регистрирует `target/debug/easytools-host` напрямую, без установки. Используется браузерными тестами для изолированного профиля (`--chromium-user-data-dir`).

Debug-движок пишет журнал в `<каталог данных>/logs/engine.log`. Полные ссылки с параметрами туда не попадают.

## Выпуск релиза

Публикуется только по отдельному решению владельца проекта.

1. Один раз: укажите репозиторий в `release.config.json`; создайте ключ подписи `node scripts/release/keygen.mjs --out <путь вне репозитория>`; выполните `node scripts/release/configure.mjs`, чтобы вписать репозиторий и открытый ключ в `installers/*`. Закрытый ключ храните вне репозитория (секрет CI). Если его потерять, установленные копии не смогут проверить обновления.
2. На каждой платформе: `cargo build --release -p easytools-engine -p easytools-host`, затем `node scripts/release/package.mjs --platform <windows-x64|macos-arm64|…> --version X.Y.Z --bin target/release --tools <каталог инструментов> --out dist/release`.
3. Соберите пакеты в одном каталоге: `node scripts/release/sign.mjs --dir dist/release --version X.Y.Z --key <закрытый ключ>`. Получатся `release.txt`, `release.txt.sig` и копии скриптов установки.
4. Загрузите содержимое `dist/release` в релиз `vX.Y.Z`.

## Тесты

```sh
cargo test --workspace                       # юнит + интеграция host/engine/aria2c/стенд
pnpm -r test && pnpm -r typecheck            # TS
pnpm test:install                            # установщик целиком в изолированном HOME (TEST_SH=dash — ещё и под dash)
cd tests/browser && pnpm exec playwright install chromium && pnpm exec playwright test   # настоящий Chromium
```

Интеграционные и браузерные тесты используют изолированные каталоги (`EASYTOOLS_DATA_DIR`, `EASYTOOLS_DOWNLOAD_DIR`) и изолированный профиль Chromium; ваши настоящие профили не затрагиваются. Эти переменные действуют только в debug-сборке.

Тестовый стенд вручную: `target/debug/easytools-stand 18080`, затем `http://127.0.0.1:18080/f/test.bin?size=104857600&rate=1048576` (параметры — в `tests/stand/src/lib.rs`). Чтобы debug-движок принял адрес 127.0.0.1, нужна `EASYTOOLS_TEST_ALLOW_LOOPBACK=1` в окружении браузера.

## Протокол

После изменения типов в `packages/protocol/rust/src/lib.rs` перегенерируйте TS: `pnpm protocol:gen`. CI проверяет, что сгенерированные файлы актуальны.
