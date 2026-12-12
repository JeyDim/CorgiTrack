use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, QueryBuilder};

use crate::error::{AppError, AppResult};
use crate::models::{Dose, DoseDetail, DoseStatus, DoseView};
use crate::services::schedules::{
    add_unscheduled_taken, get_dose_detail, mark_taken_by_api_key, postpone_dose, row_to_detail,
    snapshot_treatment_into_dose, validate_postpone_target, validate_taken_at, MarkTakenResult,
    DETAIL_SELECT,
};
use crate::state::AppState;

pub fn protected_router() -> Router<AppState> {
    Router::new()
        .route("/doses", get(list_doses).post(create_dose))
        .route("/doses/{id}/status", post(update_status))
        .route("/doses/{id}/postpone", post(postpone))
}

#[derive(Debug, Deserialize)]
pub struct KeyQuery {
    pub key: String,
}

/// GET|POST /api/doses/{id}/taken?key=... — публичная отметка приёма по api_key.
pub async fn mark_taken_public(
    State(state): State<AppState>,
    Path(dose_id): Path<i32>,
    Query(q): Query<KeyQuery>,
) -> AppResult<Json<Value>> {
    if q.key.len() < 16 {
        return Err(AppError::BadRequest("ключ слишком короткий".to_string()));
    }
    let outcome = mark_taken_by_api_key(
        &state.pool,
        dose_id,
        &q.key,
        Some("Отмечено по ссылке из календаря"),
    )
    .await?;
    match outcome {
        MarkTakenResult::Marked(d) => Ok(Json(json!({ "status": "taken", "dose_id": d.id }))),
        MarkTakenResult::AlreadyTaken(d) => Ok(Json(
            json!({ "status": "taken", "dose_id": d.id, "already_taken": true }),
        )),
        MarkTakenResult::InactiveTreatment => Err(AppError::BadRequest(
            "Назначение выключено — приём отменён".to_string(),
        )),
        MarkTakenResult::NotFound => Err(AppError::NotFound(
            "Доза не найдена или ключ неверный".to_string(),
        )),
    }
}

#[derive(Debug, Deserialize)]
pub struct DoseFilter {
    pub household_id: Option<i32>,
    pub treatment_id: Option<i32>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub status: Option<DoseStatus>,
    /// Если true — возвращать только дозы активных назначений (`t.active = TRUE`).
    pub active_only: Option<bool>,
}

/// GET /api/v1/doses — список доз с фильтрами.
pub async fn list_doses(
    State(state): State<AppState>,
    Query(filter): Query<DoseFilter>,
) -> AppResult<Json<Vec<DoseView>>> {
    let mut qb = QueryBuilder::new(DETAIL_SELECT);
    qb.push(" WHERE 1=1");
    if let Some(hh) = filter.household_id {
        // Если есть снимок — семья из снимка, иначе из живой собаки.
        qb.push(" AND CASE WHEN d.snapshot_at IS NOT NULL THEN d.household_id ELSE g.household_id END = ")
            .push_bind(hh);
    }
    if let Some(treatment_id) = filter.treatment_id {
        qb.push(" AND d.treatment_id = ").push_bind(treatment_id);
    }
    if let Some(status) = filter.status {
        qb.push(" AND d.status = ").push_bind(status);
    }
    if filter.active_only == Some(true) {
        qb.push(" AND t.active = TRUE");
    }
    if let Some(from) = filter.from {
        qb.push(" AND d.due_at >= ").push_bind(from);
    }
    if let Some(to) = filter.to {
        qb.push(" AND d.due_at <= ").push_bind(to);
    }
    qb.push(" ORDER BY d.due_at");

    let rows = qb.build().fetch_all(&state.pool).await?;
    let details: Vec<DoseDetail> = rows.iter().map(row_to_detail).collect::<Result<_, _>>()?;
    Ok(Json(details.iter().map(DoseView::from_detail).collect()))
}

#[derive(Debug, Deserialize)]
pub struct StatusUpdate {
    pub status: DoseStatus,
    pub note: Option<String>,
    pub member_id: Option<i32>,
    /// Фактический момент приёма для status = taken (отметка задним числом);
    /// по умолчанию — текущее время.
    pub taken_at: Option<DateTime<Utc>>,
}

/// POST /api/v1/doses/{id}/status — изменить статус дозы (taken/skipped/...).
pub async fn update_status(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(body): Json<StatusUpdate>,
) -> AppResult<Json<Dose>> {
    if let Some(taken_at) = body.taken_at {
        validate_taken_at(taken_at, Utc::now()).map_err(bad_request)?;
    }

    let mut tx = state.pool.begin().await?;
    let existing = sqlx::query_as::<_, Dose>("SELECT * FROM doses WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("Доза не найдена".to_string()))?;

    // Защита истории: уже принятую дозу нельзя откатить обратно в planned/skipped/missed
    // (иначе остались бы грязные `taken_at` и снимок).
    if existing.status == DoseStatus::Taken && body.status != DoseStatus::Taken {
        return Err(AppError::BadRequest(
            "Принятый приём нельзя перевести в другой статус".to_string(),
        ));
    }

    let dose = if existing.status == DoseStatus::Taken {
        // Идемпотентное обновление уже принятой дозы: не перетираем taken_at без явного запроса.
        sqlx::query_as::<_, Dose>(
            "UPDATE doses SET \
                note = COALESCE($2, note), \
                confirmed_by_member_id = COALESCE($3, confirmed_by_member_id), \
                taken_at = COALESCE($4, taken_at), \
                updated_at = now() \
             WHERE id = $1 RETURNING *",
        )
        .bind(id)
        .bind(body.note)
        .bind(body.member_id)
        .bind(body.taken_at)
        .fetch_one(&mut *tx)
        .await?
    } else {
        let updated = sqlx::query_as::<_, Dose>(
            "UPDATE doses SET \
                status = $2, \
                note = COALESCE($3, note), \
                taken_at = CASE WHEN $2 = 'taken' THEN COALESCE($5, now()) ELSE taken_at END, \
                confirmed_by_member_id = COALESCE($4, confirmed_by_member_id), \
                sequence = sequence + 1, \
                updated_at = now() \
             WHERE id = $1 RETURNING *",
        )
        .bind(id)
        .bind(body.status)
        .bind(body.note)
        .bind(body.member_id)
        .bind(body.taken_at)
        .fetch_one(&mut *tx)
        .await?;

        if updated.status == DoseStatus::Taken {
            snapshot_treatment_into_dose(&mut *tx, updated.id).await?;
            sqlx::query_as::<_, Dose>("SELECT * FROM doses WHERE id = $1")
                .bind(updated.id)
                .fetch_one(&mut *tx)
                .await?
        } else {
            updated
        }
    };

    tx.commit().await?;
    Ok(Json(dose))
}

#[derive(Debug, Deserialize)]
pub struct CreateDose {
    pub treatment_id: i32,
    /// Фактический момент приёма (не в будущем).
    pub taken_at: DateTime<Utc>,
    pub note: Option<String>,
    pub member_id: Option<i32>,
}

/// POST /api/v1/doses — добавить принятый приём вне расписания (задним числом).
pub async fn create_dose(
    State(state): State<AppState>,
    Json(body): Json<CreateDose>,
) -> AppResult<Json<DoseView>> {
    validate_taken_at(body.taken_at, Utc::now()).map_err(bad_request)?;
    let id = add_unscheduled_taken(
        &state.pool,
        body.treatment_id,
        body.taken_at,
        body.member_id,
        body.note.as_deref(),
    )
    .await?
    .ok_or_else(|| AppError::NotFound("Назначение не найдено".to_string()))?;
    dose_view(&state.pool, id).await
}

#[derive(Debug, Deserialize)]
pub struct Postpone {
    /// Новая плановая дата приёма (в будущем).
    pub due_at: DateTime<Utc>,
    pub note: Option<String>,
}

/// POST /api/v1/doses/{id}/postpone — отложить приём на другую дату.
pub async fn postpone(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(body): Json<Postpone>,
) -> AppResult<Json<DoseView>> {
    validate_postpone_target(body.due_at, Utc::now()).map_err(bad_request)?;
    let updated = postpone_dose(&state.pool, id, body.due_at, body.note.as_deref(), None).await?;
    if updated.is_none() {
        // Различаем «нет такой дозы», «уже принята» и «назначение на паузе».
        let detail = get_dose_detail(&state.pool, id).await?;
        return Err(match detail {
            None => AppError::NotFound("Доза не найдена".to_string()),
            Some(d) if d.dose.status == DoseStatus::Taken => {
                AppError::BadRequest("Принятый приём нельзя отложить".to_string())
            }
            Some(d) if d.treatment_active != Some(true) => {
                AppError::BadRequest("Назначение выключено — приём нельзя отложить".to_string())
            }
            Some(_) => AppError::BadRequest("Приём нельзя отложить".to_string()),
        });
    }
    dose_view(&state.pool, id).await
}

async fn dose_view(pool: &PgPool, id: i32) -> AppResult<Json<DoseView>> {
    get_dose_detail(pool, id)
        .await?
        .map(|d| Json(DoseView::from_detail(&d)))
        .ok_or_else(|| AppError::NotFound("Доза не найдена".to_string()))
}

fn bad_request(msg: &str) -> AppError {
    AppError::BadRequest(msg.to_string())
}
