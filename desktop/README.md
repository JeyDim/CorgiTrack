# CorgiTrack Desktop

Десктоп-клиент CorgiTrack на **Tauri 2 + Vue 3** поверх Rust API (`../server`). Позволяет полноценно вести учёт обработок и прививок собаки без Telegram:

- **Уведомления (`Dashboard`)** — ближайшие приёмы, отметка «Принято» (в том числе задним числом), «Пропустить», «Отложить» и быстрое добавление внепланового приёма.
- **Лечения (`Treatments`)** — управление таблетками (от клещей / от гельминтов) и прививками с ветклиникой, редактирование дозировки/времени/цикла без дублей, сезонная пауза с датой авто-возобновления (`resume_at`) и возобновление с выбранной даты.
- **Веткнига (`VetBook`)** — история принятых приёмов с пагинацией, штампом ветклиники, снимками старых/удалённых назначений и экспортом CSV.
- **Собаки (`Dogs`)** — управление профилями собак семьи.
- **Семья (`Family`)** — участники семьи, Telegram ID, флаг уведомлений и порядок эскалации.
- **Настройки (`Settings`)** — подключение к серверу, выбор семьи, ссылка iCal-подписки, тайминги шедулера/эскалации и проверка обновлений.

## Стек

Tauri 2 · Vue 3 (`<script setup>` + TypeScript) · Vite 8 · Pinia · vue-router (hash history) · `@lucide/vue` (SVG-иконки) · свой CSS (корги-тема).

Используемые Tauri-плагины:
- `@tauri-apps/plugin-http` — HTTP-запросы через Rust-стек без ограничений CORS/CSP/mixed-content;
- `@tauri-apps/plugin-store` — локальное хранение настроек подключения (`settings.json`);
- `@tauri-apps/plugin-dialog`, `@tauri-apps/plugin-fs`, `@tauri-apps/plugin-opener` — сохранение CSV-отчётов и открытие ссылок;
- `@tauri-apps/plugin-updater`, `@tauri-apps/plugin-process` — автообновление через GitHub Releases (`latest.json`).

## Требования

- Node.js 20+ и npm
- Rust stable (`cargo` в `PATH`)
- Windows: WebView2 (предустановлен в Windows 11)
- Linux: `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `librsvg2-dev`, `libayatana-appindicator3-dev`, `patchelf`

## Разработка

```powershell
cd desktop
npm ci
npm run tauri dev
```

Должен быть запущен бэкенд (см. [`../README.md`](../README.md)):

```powershell
# из корня репозитория
docker compose up -d postgres
cd server; cargo run --locked   # с заданным SERVICE_TOKEN в .env
```

При первом запуске в окне приложения откройте **Настройки** → впишите адрес (`http://localhost:8000`) и `SERVICE_TOKEN` → «Проверить и сохранить» → выберите семью.

## Проверка и сборка релиза

```powershell
cd desktop
npm run build        # проверка типов (vue-tsc --noEmit) + сборка фронтенда (vite build)
npm run tauri build  # нативные установщики в src-tauri/target/release/bundle/
```

Кроссплатформенные подписанные бандлы (Windows, macOS, Linux) и `latest.json` для автоапдейтера собираются автоматически в GitHub Actions ([`.github/workflows/release.yml`](../.github/workflows/release.yml)) при публикации GitHub Release.

## Структура

```text
src/
  api/        types.ts (зеркало serde-моделей), client.ts (HTTP-клиент)
  router/     index.ts (маршруты и навигация)
  stores/     settings.ts (подключение + plugin-store), toast.ts, updater.ts
  components/ AddDoseForm, DogForm, MemberForm, ModalDialog, PostponeDoseForm,
              StatusBadge, ToastHost, TreatmentForm, UpdateBanner
  views/      Dashboard.vue, Treatments.vue, VetBook.vue, Dogs.vue, Family.vue, Settings.vue
  styles/     global.css
  util/       format.ts (форматирование дат/времени с учётом таймзоны сервера)
src-tauri/    Tauri 2: Cargo.toml, tauri.conf.json, capabilities/, src/lib.rs
```

Иконки приложения генерируются из `app-icon.png`:
`npm run tauri -- icon app-icon.png`.
