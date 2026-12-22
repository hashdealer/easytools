# Протокол EasyTools v1

Источник истины — `packages/protocol/rust/src/lib.rs`; TS-типы генерируются в `packages/protocol/src/generated`. Примеры — `packages/protocol/fixtures`.

## Транспорт

- Браузер ↔ host: Native Messaging, кадр = длина u32 (little-endian) + JSON. Запрос не больше 64 КиБ, ответ не больше 1 МиБ (ограничение Chrome).
- Host ↔ Engine: те же кадры через Unix-сокет (`<каталог данных>/run/engine.sock`, права 0600, каталог 0700) или Windows named pipe `\\.\pipe\EasyTools.Engine.<SID>` с DACL текущего пользователя. Сетевых портов нет.
- Первое сообщение host → engine — внутреннее `_attach` (браузер и проверенный ID расширения). Из браузера операции, начинающиеся с `_`, отклоняются.

## Сообщения

```json
{"v":1,"id":"r42","op":"job.create","data":{"requestKey":"6f376fc1-8501-4687-aee2-6d842a510c42","sourceId":"s7","preset":"original"}}
{"v":1,"id":"r42","ok":true,"data":{"jobId":"j18","state":"queued","created":true}}
{"v":1,"id":"r43","ok":false,"error":{"code":"RATE_LIMITED","message":"source answered 429","action":"wait","retryable":true,"retryAfterMs":30000}}
{"v":1,"event":"job.changed","data":{"jobId":"j18","revision":1766400001000000,"state":"downloading", "...": "..."}}
```

- Версия: `v` от `MIN_PROTOCOL_VERSION` до `PROTOCOL_VERSION`, иначе `VERSION_INCOMPATIBLE`. `hello` возвращает версии движка, протокола и компонентов.
- Неизвестные поля в `data` отклоняются (`BAD_REQUEST`): произвольные флаги и аргументы инструментов передать нельзя.
- `job.create` идемпотентен по `requestKey`: повтор возвращает прежний `jobId` и `created: false`.
- `job.list`: `scope` = `all` | `active` | `history`, `limit` ≤ 100, `cursor` = `nextCursor` предыдущей страницы.
- `job.changed` — полный снимок задачи; не чаще 4 раз в секунду на задачу; `revision` монотонно растёт и между перезапусками движка. После переподключения клиент запрашивает `job.list` и заменяет свои данные.
- `engine.stopping` (`reason`: `idle` | `shutdown`) приходит перед закрытием соединения; следующее действие пользователя снова запускает движок.

## Команды

| op | data | Ответ |
|---|---|---|
| `hello` | `protocol`, `extensionVersion` | `HelloResponse` |
| `source.inspect` | `url` | `SourceInfo` (`sourceId`, размер или «неизвестен», Range, загрузчик) |
| `job.create` | `requestKey`, `sourceId`, `preset`, `bitrateKbps?` | `JobCreateResponse` |
| `job.list` / `job.get` | см. выше / `jobId` | `JobListResponse` / `JobSnapshot` |
| `job.pause` / `resume` / `cancel` / `retry` | `jobId` | `{}` |
| `job.priority` | `jobId`, `priority` (−10…10) | `{}` |
| `result.reveal` | `jobId` | `{}` (открывает файловый менеджер) |
| `history.clear` | `jobId?` | `{removed}` — файлы не удаляются |
| `settings.get` / `settings.update` | — / `SettingsPatch` | `Settings` |
| `source.pickFile`, `output.pickFolder`, `updates.check`, `updates.apply` | — | этапы 2–4; сейчас `UNSUPPORTED_ACTION` |

## Ошибки

`code`, `message` (технический текст без секретов), `action` (`retry`, `install`, `update`, `chooseFolder`, `freeDisk`, `checkLink`, `wait`, `reenterLink`), `retryable`, `retryAfterMs?`. Тексты для пользователя — в словаре расширения по `code`.
