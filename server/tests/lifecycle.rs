//! Интеграционные тесты жизненного цикла лечений и доз против реального PostgreSQL.
//!
//! Запуск:
//!   DATABASE_URL=postgres://postgres:postgres@localhost:5439/corgitrack \
//!     cargo test --locked --test lifecycle -- --ignored --test-threads=1

use std::net::SocketAddr;
use std::sync::Arc;

use chrono::{DateTime, Duration, NaiveTime, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use corgitrack::config::Settings;
use corgitrack::services::calendar::build_ical;
use corgitrack::services::reports::taken_csv_for_household;
use corgitrack::services::schedules::{
    auto_resume_due_treatments_at, ensure_future_doses, get_dose_detail, mark_taken,
    mark_taken_by_api_key, start_of_local_day, MarkTakenResult,
};
use corgitrack::state::AppState;
use corgitrack::util::timezone;

const TEST_TOKEN: &str = "test-service-token-12345";
const TEST_TZ: &str = "Europe/Astrakhan";

struct TestEnv {
    pool: PgPool,
    addr: SocketAddr,
    tz: Tz,
}

impl TestEnv {
    async fn start() -> Self {
        let database_url = std::env::var("DATABASE_URL")
            .expect("DATABASE_URL должен быть задан для интеграционных тестов");
        let pool = corgitrack::db::connect(&database_url)
            .await
            .expect("подключение к PostgreSQL");
        corgitrack::db::bootstrap(&pool)
            .await
            .expect("bootstrap схемы");
        // Идемпотентность: повторный запуск bootstrap не должен падать.
        corgitrack::db::bootstrap(&pool)
            .await
            .expect("повторный bootstrap схемы");

        let settings = Settings {
            database_url,
            public_base_url: "https://corgi.test".to_string(),
            app_timezone: TEST_TZ.to_string(),
            bind_addr: "127.0.0.1:0".to_string(),
            service_token: TEST_TOKEN.to_string(),
            telegram_bot_token: None,
            telegram_api_server_url: None,
        };
        let state = AppState {
            pool: pool.clone(),
            settings: Arc::new(settings),
        };
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let addr = listener.local_addr().unwrap();
        let app = corgitrack::api::router(state);
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        Self {
            pool,
            addr,
            tz: timezone(TEST_TZ),
        }
    }

    async fn req(&self, method: &str, path: &str, body: Option<Value>) -> (u16, String) {
        let mut stream = TcpStream::connect(self.addr).await.expect("tcp connect");
        let payload = body.map(|b| b.to_string());
        let mut raw = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TEST_TOKEN}\r\nConnection: close\r\n"
        );
        if let Some(ref p) = payload {
            raw.push_str("Content-Type: application/json\r\n");
            raw.push_str(&format!("Content-Length: {}\r\n", p.len()));
        }
        raw.push_str("\r\n");
        if let Some(ref p) = payload {
            raw.push_str(p);
        }
        stream.write_all(raw.as_bytes()).await.unwrap();

        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf).into_owned();
        let (head, body_part) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status: u16 = head
            .lines()
            .next()
            .unwrap_or("")
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let decoded_body = if head
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
        {
            decode_chunked(body_part)
        } else {
            body_part.to_string()
        };
        (status, decoded_body)
    }

    async fn json(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let (status, text) = self.req(method, path, body).await;
        let val = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("invalid JSON (status={status}): {e}; body={text}"));
        (status, val)
    }

    /// Создать изолированную семью и собаку для одного теста.
    async fn create_household_and_dog(&self, label: &str) -> (i32, String, i32) {
        let (st, hh) = self
            .json(
                "POST",
                "/api/v1/households",
                Some(json!({ "name": format!("Test-{label}") })),
            )
            .await;
        assert_eq!(st, 200);
        let hh_id = hh["id"].as_i64().unwrap() as i32;
        let cal_token = hh["calendar_token"].as_str().unwrap().to_string();

        let (st, dog) = self
            .json(
                "POST",
                "/api/v1/dogs",
                Some(json!({ "household_id": hh_id, "name": format!("Корги-{label}") })),
            )
            .await;
        assert_eq!(st, 200);
        let dog_id = dog["id"].as_i64().unwrap() as i32;
        (hh_id, cal_token, dog_id)
    }
}

fn decode_chunked(input: &str) -> String {
    let mut out = String::new();
    let mut rest = input;
    while let Some((size_hex, tail)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size_hex.trim(), 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        if tail.len() >= size {
            out.push_str(&tail[..size]);
            rest = tail[size..].strip_prefix("\r\n").unwrap_or(&tail[size..]);
        } else {
            break;
        }
    }
    out
}

#[tokio::test]
#[ignore = "requires PostgreSQL via DATABASE_URL"]
async fn simparica_seasonal_pause_ical_and_spring_reactivation() {
    let env = TestEnv::start().await;
    let (hh_id, cal_token, dog_id) = env.create_household_and_dog("simparica").await;

    let today = Utc::now().with_timezone(&env.tz).date_naive();
    let start_date = (today + Duration::days(2)).format("%Y-%m-%d").to_string();

    // 1. Создаём Симпарику (цикл 35 дн., активна) — дозы должны сгенерироваться сразу.
    let (st, created) = env
        .json(
            "POST",
            "/api/v1/treatments",
            Some(json!({
                "dog_id": dog_id,
                "name": "Симпарика",
                "kind": "pill",
                "category": "tick",
                "dose_label": "1 таблетка",
                "cycle_days": 35,
                "start_date": start_date,
                "reminder_time": "09:00:00",
                "active": true
            })),
        )
        .await;
    assert_eq!(st, 200);
    let tid = created["id"].as_i64().unwrap() as i32;
    assert!(created["next_due_at"].is_string());

    let planned_before: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM doses WHERE treatment_id = $1 AND status = 'planned'",
    )
    .bind(tid)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert!(
        planned_before >= 10,
        "ожидали ~10-11 доз на 370 дней, получили {planned_before}"
    );

    // Добавим один принятый приём (история за прошлое лето) через POST /doses.
    let taken_at = (Utc::now() - Duration::days(3)).to_rfc3339();
    let (st, taken_dose) = env
        .json(
            "POST",
            "/api/v1/doses",
            Some(json!({
                "treatment_id": tid,
                "taken_at": taken_at,
                "note": "Летний приём"
            })),
        )
        .await;
    assert_eq!(st, 200);
    let taken_id = taken_dose["id"].as_i64().unwrap() as i32;

    // До паузы iCal содержит и плановые дозы, и принятую.
    let ics_before = String::from_utf8(
        build_ical(&env.pool, env.tz, "https://corgi.test", &cal_token)
            .await
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert!(ics_before.contains("SEQUENCE:0"));
    assert!(ics_before.contains("LAST-MODIFIED:"));
    assert!(ics_before.contains(&format!("UID:dose-{taken_id}@corgitrack")));
    assert!(ics_before.contains("Отметить прием:"));

    // 2. Ставим Симпарику на зимнюю паузу.
    let (st, paused) = env
        .json(
            "PATCH",
            &format!("/api/v1/treatments/{tid}"),
            Some(json!({ "active": false })),
        )
        .await;
    assert_eq!(st, 200);
    assert_eq!(paused["active"], false);
    assert!(paused["paused_at"].is_string());
    assert!(paused["next_due_at"].is_null());

    // Все planned/reminded удалены, taken осталась.
    let unfinished: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM doses WHERE treatment_id = $1 AND status IN ('planned', 'reminded')",
    )
    .bind(tid)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(unfinished, 0);

    // iCal больше НЕ содержит ни одной плановой дозы и ни одной ссылки «Отметить прием»,
    // но сохраняет принятую дозу за последние 30 дней.
    let ics_paused = String::from_utf8(
        build_ical(&env.pool, env.tz, "https://corgi.test", &cal_token)
            .await
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert!(ics_paused.contains(&format!("UID:dose-{taken_id}@corgitrack")));
    assert!(!ics_paused.contains("Отметить прием:"));
    assert_eq!(ics_paused.matches("BEGIN:VEVENT").count(), 1);

    // Веткнига (GET /doses?status=taken) и CSV сохраняют принятую дозу.
    let (st, vetbook) = env
        .json(
            "GET",
            &format!("/api/v1/doses?household_id={hh_id}&status=taken"),
            None,
        )
        .await;
    assert_eq!(st, 200);
    assert_eq!(vetbook.as_array().unwrap().len(), 1);

    let csv_bytes = taken_csv_for_household(&env.pool, hh_id, env.tz)
        .await
        .unwrap();
    let csv_text = String::from_utf8_lossy(&csv_bytes);
    assert!(csv_text.contains("Симпарика"));

    // Имитируем старый start_at полгода назад, чтобы проверить, что весной зимние дозы НЕ всплывут!
    let old_winter_start = Utc::now() - Duration::days(180);
    sqlx::query("UPDATE treatments SET start_at = $2 WHERE id = $1")
        .bind(tid)
        .bind(old_winter_start)
        .execute(&env.pool)
        .await
        .unwrap();

    // 3. Весенняя реактивация с явной датой `resume_from = today + 5 days`.
    let spring_date = (today + Duration::days(5)).format("%Y-%m-%d").to_string();
    let (st, resumed) = env
        .json(
            "PATCH",
            &format!("/api/v1/treatments/{tid}"),
            Some(json!({ "active": true, "resume_from": spring_date })),
        )
        .await;
    assert_eq!(st, 200);
    assert_eq!(resumed["active"], true);
    assert!(resumed["paused_at"].is_null());
    assert!(resumed["resume_at"].is_null());
    assert!(resumed["next_due_at"].is_string());

    // Проверяем: НИ ОДНОЙ просроченной зимней дозы нет! Первая плановая строго >= spring_date.
    let min_planned: DateTime<Utc> = sqlx::query_scalar(
        "SELECT MIN(due_at) FROM doses WHERE treatment_id = $1 AND status = 'planned'",
    )
    .bind(tid)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(
        min_planned.with_timezone(&env.tz).date_naive(),
        today + Duration::days(5)
    );
}

#[tokio::test]
#[ignore = "requires PostgreSQL via DATABASE_URL"]
async fn auto_resume_by_resume_at_activates_due_and_skips_future() {
    let env = TestEnv::start().await;
    let (hh_id, _tok, dog_id) = env.create_household_and_dog("autoresume").await;
    let today = Utc::now().with_timezone(&env.tz).date_naive();

    // 1. Шаблон с resume_at = сегодня.
    let (st, t_today) = env
        .json(
            "POST",
            "/api/v1/treatments",
            Some(json!({
                "dog_id": dog_id,
                "name": "Симпарика сегодня",
                "kind": "pill",
                "category": "tick",
                "cycle_days": 35,
                "reminder_time": "09:00:00",
                "active": false,
                "resume_at": today.format("%Y-%m-%d").to_string()
            })),
        )
        .await;
    assert_eq!(st, 200);
    let id_today = t_today["id"].as_i64().unwrap() as i32;
    assert_eq!(t_today["active"], false);

    // 2. Шаблон с resume_at = 5 дней назад (сервер был выключен).
    let past_date = today - Duration::days(5);
    let (st, t_past) = env
        .json(
            "POST",
            "/api/v1/treatments",
            Some(json!({
                "dog_id": dog_id,
                "name": "Симпарика опоздала",
                "kind": "pill",
                "category": "tick",
                "cycle_days": 35,
                "reminder_time": "09:00:00",
                "active": false,
                "resume_at": past_date.format("%Y-%m-%d").to_string()
            })),
        )
        .await;
    assert_eq!(st, 200);
    let id_past = t_past["id"].as_i64().unwrap() as i32;

    // 3. Шаблон с resume_at = через 10 дней (не должен включиться).
    let future_date = today + Duration::days(10);
    let (st, t_future) = env
        .json(
            "POST",
            "/api/v1/treatments",
            Some(json!({
                "dog_id": dog_id,
                "name": "Симпарика весной",
                "kind": "pill",
                "category": "tick",
                "cycle_days": 35,
                "reminder_time": "09:00:00",
                "active": false,
                "resume_at": future_date.format("%Y-%m-%d").to_string()
            })),
        )
        .await;
    assert_eq!(st, 200);
    let id_future = t_future["id"].as_i64().unwrap() as i32;

    let resumed = auto_resume_due_treatments_at(&env.pool, env.tz, Utc::now(), 370, Some(hh_id))
        .await
        .unwrap();
    let resumed_ids: Vec<i32> = resumed.iter().map(|r| r.treatment.id).collect();
    assert!(resumed_ids.contains(&id_today));
    assert!(resumed_ids.contains(&id_past));
    assert!(!resumed_ids.contains(&id_future));

    // Для id_past не должно появиться прошлых доз (< начала сегодняшнего дня).
    let floor_today = start_of_local_day(env.tz, today);
    let past_doses: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM doses WHERE treatment_id = $1 AND due_at < $2")
            .bind(id_past)
            .bind(floor_today)
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert_eq!(past_doses, 0);

    // Третье лечение всё ещё на паузе.
    let active_future: bool = sqlx::query_scalar("SELECT active FROM treatments WHERE id = $1")
        .bind(id_future)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert!(!active_future);
}

#[tokio::test]
#[ignore = "requires PostgreSQL via DATABASE_URL"]
async fn edit_reminder_time_updates_in_place_without_duplicates() {
    let env = TestEnv::start().await;
    let (hh_id, _tok, dog_id) = env.create_household_and_dog("timeedit").await;
    let today = Utc::now().with_timezone(&env.tz).date_naive();
    let start_date = (today + Duration::days(3)).format("%Y-%m-%d").to_string();

    let (st, t) = env
        .json(
            "POST",
            "/api/v1/treatments",
            Some(json!({
                "dog_id": dog_id,
                "name": "Мильбемакс",
                "kind": "pill",
                "category": "worm",
                "cycle_days": 90,
                "start_date": start_date,
                "reminder_time": "09:00:00",
                "active": true
            })),
        )
        .await;
    assert_eq!(st, 200);
    let tid = t["id"].as_i64().unwrap() as i32;

    let before_ids: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM doses WHERE treatment_id = $1 AND status = 'planned' ORDER BY due_at",
    )
    .bind(tid)
    .fetch_all(&env.pool)
    .await
    .unwrap();
    assert!(before_ids.len() >= 4);

    // Отложим первую дозу на +2 дня, чтобы проверить сохранение её перенесённой даты
    // и обновление original_due_at без дублей.
    let first_id = before_ids[0];
    let postponed_to = Utc::now() + Duration::days(5);
    let (st, _) = env
        .json(
            "POST",
            &format!("/api/v1/doses/{first_id}/postpone"),
            Some(json!({ "due_at": postponed_to.to_rfc3339() })),
        )
        .await;
    assert_eq!(st, 200);

    // Меняем ТОЛЬКО reminder_time: 09:00 -> 20:00.
    let (st, updated) = env
        .json(
            "PATCH",
            &format!("/api/v1/treatments/{tid}"),
            Some(json!({ "reminder_time": "20:00:00" })),
        )
        .await;
    assert_eq!(st, 200);
    assert_eq!(updated["reminder_time"], "20:00:00");

    // Запускаем ensure_future_doses повторно — дублей быть не должно!
    let extra = ensure_future_doses(&env.pool, env.tz, 370, Some(hh_id))
        .await
        .unwrap();
    assert_eq!(extra, 0);

    #[derive(sqlx::FromRow)]
    struct PlannedDoseRow {
        id: i32,
        due_at: DateTime<Utc>,
        original_due_at: Option<DateTime<Utc>>,
        sequence: i32,
    }
    let after_rows = sqlx::query_as::<_, PlannedDoseRow>(
        "SELECT id, due_at, original_due_at, sequence FROM doses \
         WHERE treatment_id = $1 AND status = 'planned' ORDER BY id",
    )
    .bind(tid)
    .fetch_all(&env.pool)
    .await
    .unwrap();

    // Число доз не выросло, все id сохранились!
    let after_ids: Vec<i32> = after_rows.iter().map(|r| r.id).collect();
    assert_eq!(after_ids, before_ids);

    for row in after_rows {
        assert!(
            row.sequence >= 1,
            "sequence должен вырасти у дозы {}",
            row.id
        );
        if row.id == first_id {
            // У отложенной дозы original_due_at сдвинут на 20:00 местного, а due_at не тронут.
            let orig_time = row.original_due_at.unwrap().with_timezone(&env.tz).time();
            assert_eq!(orig_time, NaiveTime::from_hms_opt(20, 0, 0).unwrap());
        } else {
            let local_time = row.due_at.with_timezone(&env.tz).time();
            assert_eq!(local_time, NaiveTime::from_hms_opt(20, 0, 0).unwrap());
        }
    }
}

#[tokio::test]
#[ignore = "requires PostgreSQL via DATABASE_URL"]
async fn edit_cycle_days_without_start_rebuilds_from_last_taken_and_clears_postponed() {
    let env = TestEnv::start().await;
    let (hh_id, _tok, dog_id) = env.create_household_and_dog("cycle").await;
    let today = Utc::now().with_timezone(&env.tz).date_naive();
    let start_date = (today + Duration::days(10)).format("%Y-%m-%d").to_string();

    let (st, t) = env
        .json(
            "POST",
            "/api/v1/treatments",
            Some(json!({
                "dog_id": dog_id,
                "name": "Симпарика",
                "kind": "pill",
                "category": "tick",
                "cycle_days": 35,
                "start_date": start_date,
                "reminder_time": "09:00:00",
                "active": true
            })),
        )
        .await;
    assert_eq!(st, 200);
    let tid = t["id"].as_i64().unwrap() as i32;

    // Отмечаем принятую дозу 5 дней назад (last_taken).
    let taken_at = Utc::now() - Duration::days(5);
    let taken_local_date = taken_at.with_timezone(&env.tz).date_naive();
    let (st, _) = env
        .json(
            "POST",
            "/api/v1/doses",
            Some(json!({
                "treatment_id": tid,
                "taken_at": taken_at.to_rfc3339()
            })),
        )
        .await;
    assert_eq!(st, 200);

    // Откладываем первую плановую дозу.
    let first_planned: i32 = sqlx::query_scalar(
        "SELECT id FROM doses WHERE treatment_id = $1 AND status = 'planned' ORDER BY due_at LIMIT 1",
    )
    .bind(tid)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    let (st, _) = env
        .json(
            "POST",
            &format!("/api/v1/doses/{first_planned}/postpone"),
            Some(json!({ "due_at": (Utc::now() + Duration::days(12)).to_rfc3339() })),
        )
        .await;
    assert_eq!(st, 200);

    // Меняем ТОЛЬКО cycle_days: 35 -> 28 без start_date.
    let (st, _) = env
        .json(
            "PATCH",
            &format!("/api/v1/treatments/{tid}"),
            Some(json!({ "cycle_days": 28 })),
        )
        .await;
    assert_eq!(st, 200);

    // Отложенная доза сброшена, новая сетка начинается ровно от last_taken + 28 дней.
    let remaining_postponed: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM doses WHERE treatment_id = $1 AND original_due_at IS NOT NULL",
    )
    .bind(tid)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(remaining_postponed, 0);

    let first_new_due: DateTime<Utc> = sqlx::query_scalar(
        "SELECT MIN(due_at) FROM doses WHERE treatment_id = $1 AND status = 'planned'",
    )
    .bind(tid)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(
        first_new_due.with_timezone(&env.tz).date_naive(),
        taken_local_date + Duration::days(28)
    );

    // Повторный ensure_future_doses не добавляет дублей.
    assert_eq!(
        ensure_future_doses(&env.pool, env.tz, 370, Some(hh_id))
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
#[ignore = "requires PostgreSQL via DATABASE_URL"]
async fn patch_clears_nullable_fields_and_protects_taken_snapshot() {
    let env = TestEnv::start().await;
    let (hh_id, _tok, dog_id) = env.create_household_and_dog("snapshot").await;

    // 1. Создаём прививку с ПУСТЫМИ clinic и dose_label.
    let (st, t) = env
        .json(
            "POST",
            "/api/v1/treatments",
            Some(json!({
                "dog_id": dog_id,
                "name": "Нобивак",
                "kind": "vaccine",
                "cycle_days": 365,
                "reminder_time": "10:00:00",
                "active": true
            })),
        )
        .await;
    assert_eq!(st, 200);
    let tid = t["id"].as_i64().unwrap() as i32;
    assert!(t["clinic"].is_null());
    assert!(t["dose_label"].is_null());

    // 2. Отмечаем приём принятым (clinic и dose_label в момент приёма = NULL).
    let (st, taken) = env
        .json(
            "POST",
            "/api/v1/doses",
            Some(json!({
                "treatment_id": tid,
                "taken_at": (Utc::now() - Duration::hours(2)).to_rfc3339()
            })),
        )
        .await;
    assert_eq!(st, 200);
    let taken_id = taken["id"].as_i64().unwrap() as i32;

    // 3. Редактируем лечение: заполняем ранее пустые clinic, dose_label, instructions и меняем name.
    let (st, updated) = env
        .json(
            "PATCH",
            &format!("/api/v1/treatments/{tid}"),
            Some(json!({
                "name": "Нобивак DHPPi+RL",
                "clinic": "Беланта",
                "dose_label": "1 флакон",
                "instructions": "После осмотра"
            })),
        )
        .await;
    assert_eq!(st, 200);
    assert_eq!(updated["clinic"], "Беланта");
    assert_eq!(updated["dose_label"], "1 флакон");
    assert_eq!(updated["instructions"], "После осмотра");

    // Снимок старой принятой дозы НЕ должен подтянуть новые clinic/dose_label/name!
    let detail = get_dose_detail(&env.pool, taken_id).await.unwrap().unwrap();
    assert!(detail.dose.snapshot_at.is_some());
    assert_eq!(detail.name, "Нобивак");
    assert_eq!(detail.clinic, None);
    assert_eq!(detail.dose_label, None);
    assert_eq!(detail.instructions, None);

    // А в будущей плановой дозе — новые метаданные и sequence вырос на 1!
    let planned_id: i32 = sqlx::query_scalar(
        "SELECT id FROM doses WHERE treatment_id = $1 AND status = 'planned' LIMIT 1",
    )
    .bind(tid)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    let planned = get_dose_detail(&env.pool, planned_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(planned.name, "Нобивак DHPPi+RL");
    assert_eq!(planned.clinic.as_deref(), Some("Беланта"));
    assert_eq!(planned.dose_label.as_deref(), Some("1 флакон"));
    assert!(planned.dose.sequence >= 1);

    // 4. Очистка полей в NULL через PatchField!
    let (st, cleared) = env
        .json(
            "PATCH",
            &format!("/api/v1/treatments/{tid}"),
            Some(json!({
                "clinic": null,
                "dose_label": null,
                "instructions": null
            })),
        )
        .await;
    assert_eq!(st, 200);
    assert!(cleared["clinic"].is_null());
    assert!(cleared["dose_label"].is_null());
    assert!(cleared["instructions"].is_null());

    // Проверяем также CSV — в нём остаётся старое имя и пустая доза.
    let csv = String::from_utf8(
        taken_csv_for_household(&env.pool, hh_id, env.tz)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(csv.contains("Нобивак;"));
    assert!(!csv.contains("Нобивак DHPPi+RL"));
}

#[tokio::test]
#[ignore = "requires PostgreSQL via DATABASE_URL"]
async fn concurrent_ensure_future_doses_produces_zero_duplicates() {
    let env = TestEnv::start().await;
    let (hh_id, _tok, dog_id) = env.create_household_and_dog("race").await;

    let (st, t) = env
        .json(
            "POST",
            "/api/v1/treatments",
            Some(json!({
                "dog_id": dog_id,
                "name": "Витамины",
                "kind": "pill",
                "cycle_days": 14,
                "active": true
            })),
        )
        .await;
    assert_eq!(st, 200);
    let tid = t["id"].as_i64().unwrap() as i32;

    // Сотрём сгенерированные дозы и запустим 4 параллельных вызова ensure_future_doses.
    sqlx::query("DELETE FROM doses WHERE treatment_id = $1")
        .bind(tid)
        .execute(&env.pool)
        .await
        .unwrap();

    let tasks: Vec<_> = (0..4)
        .map(|_| {
            let pool = env.pool.clone();
            let tz = env.tz;
            tokio::spawn(async move { ensure_future_doses(&pool, tz, 370, Some(hh_id)).await })
        })
        .collect();
    for handle in tasks {
        handle.await.unwrap().unwrap();
    }

    let dup_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM ( \
             SELECT COALESCE(original_due_at, due_at) AS slot \
             FROM doses WHERE treatment_id = $1 \
             GROUP BY slot HAVING COUNT(*) > 1 \
         ) d",
    )
    .bind(tid)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(dup_count, 0);
}

#[tokio::test]
#[ignore = "requires PostgreSQL via DATABASE_URL"]
async fn guards_member_delete_dog_delete_and_settings_timezone() {
    let env = TestEnv::start().await;
    let (hh_id, _tok, dog_id) = env.create_household_and_dog("guards").await;
    let (other_hh, _tok2, _other_dog) = env.create_household_and_dog("other").await;

    // GET /settings возвращает app_timezone.
    let (st, settings) = env.json("GET", "/api/v1/settings", None).await;
    assert_eq!(st, 200);
    assert_eq!(settings["app_timezone"], TEST_TZ);

    // Создаём членов двух разных семей.
    let tg1: i64 = 900_000_000 + (hh_id as i64) * 10 + 1;
    let tg2: i64 = 900_000_000 + (other_hh as i64) * 10 + 2;
    let (st, m1) = env
        .json(
            "POST",
            "/api/v1/members",
            Some(
                json!({ "household_id": hh_id, "display_name": "Хозяин", "telegram_user_id": tg1 }),
            ),
        )
        .await;
    assert_eq!(st, 200);
    let m1_id = m1["id"].as_i64().unwrap() as i32;

    let (st, _) = env
        .json(
            "POST",
            "/api/v1/members",
            Some(json!({ "household_id": other_hh, "display_name": "Чужой", "telegram_user_id": tg2 })),
        )
        .await;
    assert_eq!(st, 200);

    // Создаём лечение.
    let (st, t) = env
        .json(
            "POST",
            "/api/v1/treatments",
            Some(json!({
                "dog_id": dog_id,
                "name": "Дронтал",
                "kind": "pill",
                "category": "worm",
                "cycle_days": 90,
                "active": true
            })),
        )
        .await;
    assert_eq!(st, 200);
    let tid = t["id"].as_i64().unwrap() as i32;

    let (dose_id, api_key): (i32, String) = sqlx::query_as(
        "SELECT id, api_key FROM doses WHERE treatment_id = $1 AND status = 'planned' ORDER BY due_at LIMIT 1",
    )
    .bind(tid)
    .fetch_one(&env.pool)
    .await
    .unwrap();

    // Чужой пользователь Telegram не может отметить чужую дозу.
    assert!(matches!(
        mark_taken(&env.pool, dose_id, tg2, None).await.unwrap(),
        MarkTakenResult::NotFound
    ));

    // Свой пользователь отмечает принятой -> Marked; повторно -> AlreadyTaken (taken_at не меняется).
    let first = match mark_taken(&env.pool, dose_id, tg1, None).await.unwrap() {
        MarkTakenResult::Marked(d) => d,
        other => panic!("expected Marked, got {other:?}"),
    };
    let second = match mark_taken_by_api_key(&env.pool, dose_id, &api_key, None)
        .await
        .unwrap()
    {
        MarkTakenResult::AlreadyTaken(d) => d,
        other => panic!("expected AlreadyTaken, got {other:?}"),
    };
    assert_eq!(first.taken_at, second.taken_at);

    // Откат taken -> planned через API запрещён (400).
    let (st, _) = env
        .json(
            "POST",
            &format!("/api/v1/doses/{dose_id}/status"),
            Some(json!({ "status": "planned" })),
        )
        .await;
    assert_eq!(st, 400);

    // Удаление члена семьи, подтвердившего дозу, НЕ падает по FK (ON DELETE SET NULL).
    let (st, _) = env
        .json("DELETE", &format!("/api/v1/members/{m1_id}"), None)
        .await;
    assert_eq!(st, 200);

    // Удаление лечения оставляет taken-дозу сиротой (treatment_id IS NULL, dog_id = dog_id).
    let (st, _) = env
        .json("DELETE", &format!("/api/v1/treatments/{tid}"), None)
        .await;
    assert_eq!(st, 200);
    let orphan_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM doses WHERE id = $1 AND treatment_id IS NULL)",
    )
    .bind(dose_id)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert!(orphan_exists);

    // Удаление собаки зачищает и отвязанные сиротские дозы!
    let (st, _) = env
        .json("DELETE", &format!("/api/v1/dogs/{dog_id}"), None)
        .await;
    assert_eq!(st, 200);
    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM doses WHERE id = $1")
        .bind(dose_id)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(remaining, 0);
}
