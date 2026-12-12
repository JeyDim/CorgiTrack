# CorgiTrack 🐕

> Учёт таблеток и прививок собаки: Rust-бэкенд (API + Telegram-бот + iCal) и десктоп-клиент на Tauri 2 + Vue 3.

[![CI](https://github.com/JeyDim/CorgiTrack/actions/workflows/ci.yml/badge.svg)](https://github.com/JeyDim/CorgiTrack/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/JeyDim/CorgiTrack?sort=semver)](https://github.com/JeyDim/CorgiTrack/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

Лёгкая семейная система учёта обработок и прививок собаки, рассчитанная на работу сервера на Raspberry Pi и удобное управление с десктопа или из Telegram:

- **PostgreSQL** — основное хранилище данных (схема создаётся и обновляется идемпотентно при старте).
- **HTTP API (axum)** с Bearer-авторизацией (`SERVICE_TOKEN`) для десктоп-клиента и интеграций.
- **Десктоп-клиент (Tauri 2 + Vue 3)** — уведомления о ближайших приёмах, управление назначениями (включая сезонную паузу), веткнига с историей и штампом ветклиники, раздел собак, семья и настройки, а также встроенный автоапдейтер через GitHub Releases.
- **Telegram-бот (teloxide)** — семейные напоминания с пошаговой эскалацией, подтверждением приёма и кнопкой «Отложить на завтра».
- **iCal-подписка (`.ics`)** для Google Calendar / Apple Calendar с актуальной фильтрацией и ревизиями событий (`SEQUENCE`, `LAST-MODIFIED`).
- **CSV-отчёт** с историей принятых доз.

## Основные возможности

- **Таблетки и прививки:** разделение таблеток по категориям (`tick` — от клещей, `worm` — от гельминтов) и прививки (`vaccine`) с привязкой к ветклинике (`clinic`).
- **Гибкий жизненный цикл назначений:**
  - редактирование дозировки, времени, цикла и даты старта с пересчётом будущих слотов без дублей;
  - сезонная пауза (`active = false`, `paused_at`) с опциональной датой авто-возобновления (`resume_at`) и ручным возобновлением с выбранной даты (`resume_from`);
  - снимки (snapshots) назначений в принятых дозах — изменение или удаление лечения не портит историю приёмов и веткнигу.
- **Управление приёмами:** отметка приёма (в том числе задним числом с указанием `taken_at`), перенос на другую дату (`postpone`) и ручное добавление внепланового приёма.

## Стек

- **Сервер (`server/`):** Rust · axum · sqlx (PostgreSQL) · teloxide · chrono/chrono-tz · icalendar · csv — всё на `rustls` (без OpenSSL).
- **Десктоп (`desktop/`):** Tauri 2 · Vue 3 (`<script setup>`, TypeScript) · Vite · Pinia · vue-router · `@lucide/vue` · `plugin-http` · `plugin-store` · `plugin-updater`.

## Репозиторий

- `server/` — Rust-бэкенд: HTTP API (axum), Telegram-бот, iCal, CSV-отчёты, фоновый шедулер.
- `desktop/` — десктоп-клиент на Tauri 2 + Vue 3 (подробнее в [`desktop/README.md`](desktop/README.md)).
- `scripts/` — вспомогательные скрипты (`set-version.sh` для синхронного обновления версии).
- `.github/workflows/` — `ci.yml` (проверки на push/PR) и `release.yml` (сборка Docker-образа и Tauri-бандлов при публикации релиза).

## Локальный запуск

### Бэкенд

```powershell
copy .env.example .env   # впишите SERVICE_TOKEN (и при необходимости TELEGRAM_BOT_TOKEN)
docker compose up -d postgres
cd server
cargo run --locked
```

Проверка:

- API health: `http://localhost:8000/health`
- ссылка календаря: команда бота `/calendar` или `GET /api/v1/households/{id}/calendar-url`

Нужен Rust (stable). Сборка релиза бинарника: `cargo build --release --locked` — результат в `server/target/release/corgitrack`.

### Десктоп-клиент

```powershell
cd desktop
npm ci
npm run tauri dev
```

При первом запуске откройте **Настройки**, укажите URL сервера (`http://localhost:8000`) и `SERVICE_TOKEN`, нажмите «Проверить и сохранить» и выберите семью. Подробнее — в [`desktop/README.md`](desktop/README.md).

## Запуск сервера через Docker

```powershell
copy .env.example .env
docker compose up --build
```

Приложение доступно на `http://localhost:8000`. Внутри Compose база — хост `postgres`, при локальном `cargo run` в `.env` оставьте `localhost`.

Для Raspberry Pi (`linux/arm64`) образ можно собрать прямо на устройстве (`docker compose up --build`) или кросс-сборкой: `docker buildx build --platform linux/arm64 ./server`.

## Схема и совместимость

При старте сервис идемпотентно применяет `server/migrations/0001_bootstrap.sql`: создаёт типы, таблицы, колонки-снимки, поля паузы и индексы, не ломая существующую БД.

## Минимальные начальные данные

Семью, собаку, участников и назначения можно завести прямо в десктоп-клиенте, через API (`/api/v1/...`) или SQL:

```sql
insert into households (name, calendar_token) values ('Семья', md5(random()::text));

insert into dogs (household_id, name)
select id, 'Корги' from households where name = 'Семья';

insert into family_members (household_id, display_name, telegram_user_id)
select id, 'Я', 111111111 from households where name = 'Семья';

insert into treatments
  (dog_id, name, kind, category, dose_label, cycle_days, start_at, reminder_time, instructions, active)
select d.id, 'Симпарика', 'pill', 'tick', '1 таблетка', 35, now(), '09:00', 'Дать после еды', true
from dogs d
join households h on h.id = d.household_id
where h.name = 'Семья';
```

`cycle_days` задаёт период приёма. Прививки — та же модель с `kind = 'vaccine'`, `category = NULL` и опциональным полем `clinic`.

## Конфигурация (переменные окружения)

| Переменная | По умолчанию | Назначение |
|---|---|---|
| `DATABASE_URL` | `postgres://corgitrack:corgitrack@localhost:5432/corgitrack` | строка подключения (схема `postgres://`) |
| `SERVICE_TOKEN` | `change-me` | Bearer-токен для `/api/v1/**` |
| `PUBLIC_BASE_URL` | `http://localhost:8000` | базовый URL в ссылках календаря |
| `APP_TIMEZONE` | `Europe/Astrakhan` | таймзона для расчёта времени приёма и календаря |
| `BIND_ADDR` | `0.0.0.0:8000` | адрес HTTP-сервера |
| `TELEGRAM_BOT_TOKEN` | — | если пусто, бот и шедулер напоминаний отключены |
| `TELEGRAM_API_SERVER_URL` | `https://tgproxy.advsrvone.pw/` | кастомный Bot API server; очистите для прямого доступа |
| `RUST_LOG` | `info` | уровень логирования |

> Тайминги эскалации, окно напоминаний и период шедулера хранятся в БД (таблица `app_settings`) и правятся на лету через `GET/PATCH /api/v1/settings` или экран **Настройки** в десктопе. Шедулер перечитывает их каждый тик, перезапуск не нужен.

## HTTP API

Публичные (без токена):

- `GET /health`
- `GET /calendar/{token}.ics` — iCal-подписка по `calendar_token` семьи
- `GET|POST /api/doses/{id}/taken?key=…` — отметка приёма по ссылке из календаря

Защищённые — заголовок `Authorization: Bearer <SERVICE_TOKEN>`, префикс `/api/v1`:

- `households` · `dogs` · `members` · `treatments` — CRUD (`GET` список, `POST` создать, `GET|PATCH|DELETE /{id}`). В `treatments` поддерживаются `start_date`, `category` (`tick|worm`), `clinic`, `active`, `resume_at` и `resume_from`.
- `GET /doses?household_id=&treatment_id=&from=&to=&status=&active_only=` — список доз (с учётом снимков удалённых/изменённых назначений)
- `POST /doses` — добавить принятый приём вне расписания / задним числом (`{ "treatment_id", "taken_at", "note"?, "member_id"? }`)
- `POST /doses/{id}/status` — обновить статус дозы (`{ "status": "taken|skipped|...", "note"?, "member_id"?, "taken_at"? }`)
- `POST /doses/{id}/postpone` — отложить приём на другую дату (`{ "due_at", "note"? }`)
- `GET /households/{id}/due?lookahead_hours=24` — ближайшие дозы
- `GET /households/{id}/report.csv` — CSV принятых доз
- `GET /households/{id}/calendar-url` — готовая ссылка iCal (`{ "calendar_url": "..." }`)
- `GET /settings` — операционные настройки шедулера + `app_timezone` сервера
- `PATCH /settings` — частичное обновление настроек (`escalation_first_delay_minutes`, `escalation_step_minutes`, `reminder_lookahead_minutes`, `scheduler_tick_seconds`)

Пример:

```bash
curl -H "Authorization: Bearer $SERVICE_TOKEN" http://localhost:8000/api/v1/households
```

CORS разрешён для всех источников (включая десктоп-клиент на Tauri).

## Telegram-бот и эскалация

По умолчанию клиент ходит через кастомный Bot API server (`TELEGRAM_API_SERVER_URL`).

Команды:

- `/start` — привязывает Telegram-пользователя, если его ID уже есть в `family_members.telegram_user_id`; иначе бот сообщает ваш ID.
- `/today` — ближайшие дозы (с кнопками «Принято» и «Отложить на завтра»).
- `/calendar` — ссылка iCal для Google/Apple Calendar.
- `/report` — CSV с датами принятых доз.

### Эскалация напоминаний

Напоминания рассылаются по очереди — в порядке `family_members.escalation_order` (`0` уведомляется первым):

1. В момент приёма первое напоминание получает только участник с `escalation_order = 0`.
2. Если за `escalation_first_delay_minutes` (по умолчанию 30 мин) никто не подтвердил приём — тому же участнику приходит повторный вопрос.
3. Далее каждые `escalation_step_minutes` (по умолчанию 5 мин) уведомляется следующий участник по списку.
4. Когда список исчерпан, доза помечается пропущенной (`missed`), а первому участнику уходит уведомление об этом.

Любое нажатие «Принято» закрывает дозу и останавливает эскалацию для всей семьи. Учитываются только участники с `notify = true` и заданным `telegram_user_id`. Кроме того, фоновый шедулер автоматически возобновляет сезонные назначения на паузе при наступлении даты `resume_at`.

## Модель синхронизации календаря (iCal)

Подписка `/calendar/{token}.ics` работает в Apple/Google Calendar без OAuth:

- в ленту попадают только актуальные `planned`/`reminded` дозы активных назначений (`active = true`) и принятые (`taken`) дозы за последние 30 дней; выключенные назначения, `missed` и `skipped` исключаются;
- события содержат `SEQUENCE` и `LAST-MODIFIED` для корректного обновления перенесённых/изменённых приёмов;
- у непринятых доз добавлена персональная ссылка для быстрой отметки приёма; для принятых она убирается.

Отмечать, откладывать и добавлять приёмы можно в десктоп-клиенте, в Telegram-боте или по ссылке из календаря.

## Тесты и проверки

```powershell
# Юнит-тесты сервера (не требуют БД)
cd server
cargo fmt --all --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked

# Интеграционные тесты жизненного цикла против PostgreSQL
$env:DATABASE_URL="postgres://corgitrack:corgitrack@localhost:5432/corgitrack"
cargo test --locked --test lifecycle -- --ignored --test-threads=1

# Проверка типов и сборка фронтенда десктопа
cd ..\desktop
npm ci
npm run build
```

## Сборка и выпуск релиза

Релиз полностью автоматизирован через GitHub Actions ([`.github/workflows/release.yml`](.github/workflows/release.yml)) и запускается при **публикации GitHub Release** с тегом вида `vX.Y.Z` (например, `v2.4.0`):

1. **Проставление версии:** workflow берёт версию из тега (отбрасывая ведущую `v`) и запускает [`scripts/set-version.sh`](scripts/set-version.sh), который синхронно обновляет версию в `server/Cargo.toml`, `desktop/src-tauri/Cargo.toml`, `desktop/package.json` и `desktop/src-tauri/tauri.conf.json`.
2. **Сервер (`job: server`):** нативно на `ubuntu-24.04-arm` собирается Docker-образ `linux/arm64` (для Raspberry Pi) и пушится в приватный registry (секреты `REGISTRY`, `REGISTRY_USERNAME`, `REGISTRY_PASSWORD`, `IMAGE_NAME`) с тегами `<version>` и `latest`.
3. **Десктоп (`job: desktop`):** на `windows-latest`, `macos-latest` и `ubuntu-22.04` через `tauri-apps/tauri-action` собираются установщики Tauri, подписываются ключом апдейтера (`TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`) и вместе с `latest.json` автоматически прикрепляются к опубликованному GitHub Release.

Как выпустить новый релиз:

1. Убедитесь, что `master` зелёный в CI ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)).
2. Создайте и опубликуйте Release на GitHub (или через `gh release create v2.4.0 --target master --generate-notes`).
3. После завершения workflow `Release` серверный образ появится в registry под тегами `2.4.0` и `latest`, а десктоп-клиенты автоматически увидят обновление через встроенный апдейтер.

## Как внести вклад

Issues и pull request'ы приветствуются! Перед началом загляните в:

- [CONTRIBUTING.md](CONTRIBUTING.md) — настройка окружения, стиль кода и процесс PR.
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) — правила общения в проекте.
- [SECURITY.md](SECURITY.md) — как сообщить об уязвимости.

## Лицензия

[MIT](LICENSE) © Sergey Novik
