use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgExecutor, Row};

use crate::error::{AppError, AppResult};
use crate::models::{PatchField, PillCategory, Treatment, TreatmentKind, TreatmentView};
use crate::services::schedules::{
    auto_resume_due_treatments, combine_date_due, combine_due, next_upcoming_date,
    reconcile_treatment_doses,
};
use crate::state::AppState;
use crate::util::timezone;

const HORIZON_DAYS: i64 = 370;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/treatments", get(list).post(create))
        .route(
            "/treatments/{id}",
            get(get_one).patch(update).delete(delete),
        )
}

#[derive(Debug, Deserialize)]
pub struct TreatmentFilter {
    pub dog_id: Option<i32>,
    pub household_id: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct CreateTreatment {
    pub dog_id: i32,
    pub name: String,
    pub kind: TreatmentKind,
    /// Категория таблетки (для kind = Pill): tick / worm.
    pub category: Option<PillCategory>,
    pub dose_label: Option<String>,
    pub cycle_days: i32,
    /// Календарная дата первого приёма в APP_TIMEZONE (предпочтительно, без сдвига таймзон).
    pub start_date: Option<NaiveDate>,
    /// Обратная совместимость: RFC3339-метка старта.
    pub start_at: Option<DateTime<Utc>>,
    /// Формат HH:MM:SS; по умолчанию 09:00:00.
    pub reminder_time: Option<NaiveTime>,
    pub instructions: Option<String>,
    pub active: Option<bool>,
    /// Ветклиника (для прививок).
    pub clinic: Option<String>,
    /// Опциональная дата авто-возобновления (если создаётся выключенный/сезонный шаблон).
    pub resume_at: Option<NaiveDate>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateTreatment {
    pub name: Option<String>,
    pub kind: Option<TreatmentKind>,
    #[serde(default)]
    pub category: PatchField<PillCategory>,
    #[serde(default)]
    pub dose_label: PatchField<String>,
    pub cycle_days: Option<i32>,
    /// Календарная дата нового старта/ближайшего приёма в APP_TIMEZONE.
    pub start_date: Option<NaiveDate>,
    /// Обратная совместимость: RFC3339-метка старта.
    pub start_at: Option<DateTime<Utc>>,
    pub reminder_time: Option<NaiveTime>,
    #[serde(default)]
    pub instructions: PatchField<String>,
    pub active: Option<bool>,
    #[serde(default)]
    pub clinic: PatchField<String>,
    /// Дата авто-возобновления при паузе (можно очистить через `null`).
    #[serde(default)]
    pub resume_at: PatchField<NaiveDate>,
    /// Дата первого приёма при ручном возобновлении (`active: false -> true`).
    pub resume_from: Option<NaiveDate>,
}

fn trim_nonempty(opt: Option<String>) -> Option<String> {
    opt.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn default_reminder_time() -> NaiveTime {
    NaiveTime::from_hms_opt(9, 0, 0).unwrap_or(NaiveTime::MIN)
}

async fn fetch_next_due_at<'e, E: PgExecutor<'e>>(
    executor: E,
    treatment_id: i32,
) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT MIN(due_at) FROM doses \
         WHERE treatment_id = $1 AND status IN ('planned', 'reminded')",
    )
    .bind(treatment_id)
    .fetch_one(executor)
    .await
}

fn row_to_treatment_view(row: &sqlx::postgres::PgRow) -> Result<TreatmentView, sqlx::Error> {
    let treatment = Treatment {
        id: row.try_get("id")?,
        dog_id: row.try_get("dog_id")?,
        name: row.try_get("name")?,
        kind: row.try_get("kind")?,
        category: row.try_get("category")?,
        dose_label: row.try_get("dose_label")?,
        cycle_days: row.try_get("cycle_days")?,
        start_at: row.try_get("start_at")?,
        reminder_time: row.try_get("reminder_time")?,
        instructions: row.try_get("instructions")?,
        active: row.try_get("active")?,
        clinic: row.try_get("clinic")?,
        paused_at: row.try_get("paused_at")?,
        resume_at: row.try_get("resume_at")?,
        updated_at: row.try_get("updated_at")?,
        created_at: row.try_get("created_at")?,
    };
    let next_due_at: Option<DateTime<Utc>> = row.try_get("next_due_at")?;
    Ok(TreatmentView {
        treatment,
        next_due_at,
    })
}

async fn list(
    State(state): State<AppState>,
    Query(filter): Query<TreatmentFilter>,
) -> AppResult<Json<Vec<TreatmentView>>> {
    let tz = timezone(&state.settings.app_timezone);
    auto_resume_due_treatments(&state.pool, tz, HORIZON_DAYS, filter.household_id).await?;

    let rows = sqlx::query(
        "SELECT t.*, \
                (SELECT MIN(d.due_at) \
                 FROM doses d \
                 WHERE d.treatment_id = t.id \
                   AND d.status IN ('planned', 'reminded')) AS next_due_at \
         FROM treatments t \
         JOIN dogs g ON g.id = t.dog_id \
         WHERE ($1::int IS NULL OR t.dog_id = $1) \
           AND ($2::int IS NULL OR g.household_id = $2) \
         ORDER BY t.id",
    )
    .bind(filter.dog_id)
    .bind(filter.household_id)
    .fetch_all(&state.pool)
    .await?;

    let views: Vec<TreatmentView> = rows
        .iter()
        .map(row_to_treatment_view)
        .collect::<Result<_, _>>()?;
    Ok(Json(views))
}

async fn create(
    State(state): State<AppState>,
    Json(body): Json<CreateTreatment>,
) -> AppResult<Json<TreatmentView>> {
    let name = body.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::BadRequest(
            "Название назначения не может быть пустым".to_string(),
        ));
    }
    if body.cycle_days < 1 {
        return Err(AppError::BadRequest(
            "Цикл должен быть не меньше 1 дня".to_string(),
        ));
    }

    let dog_exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM dogs WHERE id = $1)")
        .bind(body.dog_id)
        .fetch_one(&state.pool)
        .await?;
    if !dog_exists {
        return Err(AppError::NotFound("Собака не найдена".to_string()));
    }

    let tz = timezone(&state.settings.app_timezone);
    let now = Utc::now();
    let reminder_time = body.reminder_time.unwrap_or_else(default_reminder_time);
    let active = body.active.unwrap_or(true);

    let (category, clinic) = match body.kind {
        TreatmentKind::Pill => (body.category, None),
        TreatmentKind::Vaccine => (None, trim_nonempty(body.clinic)),
    };
    let dose_label = trim_nonempty(body.dose_label);
    let instructions = trim_nonempty(body.instructions);

    let start_at = if let Some(d) = body.start_date {
        combine_date_due(tz, d, reminder_time)
    } else if let Some(dt) = body.start_at {
        combine_due(tz, dt, reminder_time)
    } else if active {
        combine_date_due(
            tz,
            next_upcoming_date(tz, now, reminder_time),
            reminder_time,
        )
    } else {
        let fallback_date = body
            .resume_at
            .unwrap_or_else(|| now.with_timezone(&tz).date_naive());
        combine_date_due(tz, fallback_date, reminder_time)
    };

    let paused_at = if active { None } else { Some(now) };
    let resume_at = if active { None } else { body.resume_at };

    let mut tx = state.pool.begin().await?;
    let row = sqlx::query_as::<_, Treatment>(
        "INSERT INTO treatments \
            (dog_id, name, kind, dose_label, cycle_days, start_at, reminder_time, \
             instructions, active, clinic, category, paused_at, resume_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
         RETURNING *",
    )
    .bind(body.dog_id)
    .bind(name)
    .bind(body.kind)
    .bind(dose_label)
    .bind(body.cycle_days)
    .bind(start_at)
    .bind(reminder_time)
    .bind(instructions)
    .bind(active)
    .bind(clinic)
    .bind(category)
    .bind(paused_at)
    .bind(resume_at)
    .fetch_one(&mut *tx)
    .await?;

    let final_row =
        reconcile_treatment_doses(&mut tx, tz, now, HORIZON_DAYS, None, &row, false).await?;
    let next_due_at = fetch_next_due_at(&mut *tx, final_row.id).await?;
    tx.commit().await?;

    Ok(Json(TreatmentView {
        treatment: final_row,
        next_due_at,
    }))
}

async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> AppResult<Json<TreatmentView>> {
    let row = sqlx::query(
        "SELECT t.*, \
                (SELECT MIN(d.due_at) \
                 FROM doses d \
                 WHERE d.treatment_id = t.id \
                   AND d.status IN ('planned', 'reminded')) AS next_due_at \
         FROM treatments t WHERE t.id = $1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;

    match row {
        Some(r) => Ok(Json(row_to_treatment_view(&r)?)),
        None => Err(AppError::NotFound("Назначение не найдено".to_string())),
    }
}

async fn update(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(body): Json<UpdateTreatment>,
) -> AppResult<Json<TreatmentView>> {
    let tz = timezone(&state.settings.app_timezone);
    let now = Utc::now();

    let mut tx = state.pool.begin().await?;
    let old = sqlx::query_as::<_, Treatment>("SELECT * FROM treatments WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("Назначение не найдено".to_string()))?;

    let new_name = match body.name {
        Some(n) => {
            let trimmed = n.trim().to_string();
            if trimmed.is_empty() {
                return Err(AppError::BadRequest(
                    "Название назначения не может быть пустым".to_string(),
                ));
            }
            trimmed
        }
        None => old.name.clone(),
    };

    let new_cycle_days = match body.cycle_days {
        Some(c) if c < 1 => {
            return Err(AppError::BadRequest(
                "Цикл должен быть не меньше 1 дня".to_string(),
            ));
        }
        Some(c) => c,
        None => old.cycle_days,
    };

    let new_kind = body.kind.unwrap_or(old.kind);
    let new_reminder_time = body.reminder_time.unwrap_or(old.reminder_time);
    let new_dose_label = body.dose_label.apply_trimmed(old.dose_label.clone());
    let new_instructions = body.instructions.apply_trimmed(old.instructions.clone());

    let (new_category, new_clinic) = match new_kind {
        TreatmentKind::Pill => (body.category.apply_to(old.category), None),
        TreatmentKind::Vaccine => (None, body.clinic.apply_trimmed(old.clinic.clone())),
    };

    let new_active = body.active.unwrap_or(old.active);
    let (new_paused_at, new_resume_at) = match (old.active, new_active) {
        (true, false) => (Some(now), body.resume_at.apply_to(None)),
        (false, true) => (None, None),
        (false, false) => (
            old.paused_at.or(Some(now)),
            body.resume_at.apply_to(old.resume_at),
        ),
        (true, true) => (None, None),
    };

    let explicit_date = body
        .resume_from
        .or(body.start_date)
        .or_else(|| body.start_at.map(|dt| dt.with_timezone(&tz).date_naive()));

    let new_start_at = if !old.active && new_active {
        let resume_date =
            explicit_date.unwrap_or_else(|| next_upcoming_date(tz, now, new_reminder_time));
        combine_date_due(tz, resume_date, new_reminder_time)
    } else if let Some(d) = explicit_date {
        combine_date_due(tz, d, new_reminder_time)
    } else if new_reminder_time != old.reminder_time {
        combine_due(tz, old.start_at, new_reminder_time)
    } else {
        old.start_at
    };

    let updated = sqlx::query_as::<_, Treatment>(
        "UPDATE treatments SET \
            name = $2, \
            kind = $3, \
            dose_label = $4, \
            cycle_days = $5, \
            start_at = $6, \
            reminder_time = $7, \
            instructions = $8, \
            active = $9, \
            clinic = $10, \
            category = $11, \
            paused_at = $12, \
            resume_at = $13, \
            updated_at = now() \
         WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(new_name)
    .bind(new_kind)
    .bind(new_dose_label)
    .bind(new_cycle_days)
    .bind(new_start_at)
    .bind(new_reminder_time)
    .bind(new_instructions)
    .bind(new_active)
    .bind(new_clinic)
    .bind(new_category)
    .bind(new_paused_at)
    .bind(new_resume_at)
    .fetch_one(&mut *tx)
    .await?;

    let final_row = reconcile_treatment_doses(
        &mut tx,
        tz,
        now,
        HORIZON_DAYS,
        Some(&old),
        &updated,
        explicit_date.is_some(),
    )
    .await?;

    let next_due_at = fetch_next_due_at(&mut *tx, final_row.id).await?;
    tx.commit().await?;

    Ok(Json(TreatmentView {
        treatment: final_row,
        next_due_at,
    }))
}

async fn delete(State(state): State<AppState>, Path(id): Path<i32>) -> AppResult<Json<Value>> {
    let mut tx = state.pool.begin().await?;

    // Перед удалением фиксируем снимок настроек назначения/собаки в ПРИНЯТЫЕ дозы
    // (если снимок ещё не был снят), чтобы после удаления (treatment_id → NULL по ON DELETE SET NULL)
    // история приёмов сохранила название, тип, дозу, клинику и принадлежность к собаке/семье.
    sqlx::query(
        "UPDATE doses SET \
            treatment_name = t.name, \
            kind           = t.kind, \
            category       = t.category, \
            dose_label     = t.dose_label, \
            instructions   = t.instructions, \
            cycle_days     = t.cycle_days, \
            clinic         = t.clinic, \
            dog_name       = g.name, \
            dog_id         = g.id, \
            household_id   = g.household_id, \
            snapshot_at    = now(), \
            updated_at     = now() \
         FROM treatments t JOIN dogs g ON g.id = t.dog_id \
         WHERE doses.treatment_id = $1 AND t.id = $1 \
           AND doses.status = 'taken' AND doses.snapshot_at IS NULL",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;

    // Непринятые дозы (запланированные/напомненные/пропущенные) — это будущее
    // расписание, а не история приёмов. Удаляем их, чтобы не плодить «сирот»;
    // в живых остаётся только история принятых доз.
    sqlx::query("DELETE FROM doses WHERE treatment_id = $1 AND status <> 'taken'")
        .bind(id)
        .execute(&mut *tx)
        .await?;

    let result = sqlx::query("DELETE FROM treatments WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Назначение не найдено".to_string()));
    }

    tx.commit().await?;
    Ok(Json(json!({ "deleted": id })))
}
