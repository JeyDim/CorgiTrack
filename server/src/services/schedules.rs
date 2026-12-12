use std::collections::HashSet;

use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Utc};
use chrono_tz::Tz;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, PgExecutor, PgPool, Postgres, Row, Transaction};

use crate::models::{Dose, DoseDetail, DoseStatus, FamilyMember, Household, Treatment};
use crate::util::{generate_api_key, local_to_utc};

/// Начало локальных суток `local_date` в часовом поясе `tz`, выраженное в UTC.
pub fn start_of_local_day(tz: Tz, local_date: NaiveDate) -> DateTime<Utc> {
    local_to_utc(tz, local_date.and_time(NaiveTime::MIN))
}

/// Плановое UTC-время приёма для календарной даты `local_date` и времени `reminder_time` в `tz`.
pub fn combine_date_due(tz: Tz, local_date: NaiveDate, reminder_time: NaiveTime) -> DateTime<Utc> {
    local_to_utc(tz, local_date.and_time(reminder_time))
}

/// Плановое UTC-время приёма для дня `day`, взяв время `reminder_time` в локальной зоне.
pub fn combine_due(tz: Tz, day: DateTime<Utc>, reminder_time: NaiveTime) -> DateTime<Utc> {
    let local_date = day.with_timezone(&tz).date_naive();
    combine_date_due(tz, local_date, reminder_time)
}

/// Ближайшая не прошедшая календарная дата в `tz`: сегодня, если `reminder_time` ещё впереди,
/// иначе завтра.
pub fn next_upcoming_date(tz: Tz, now: DateTime<Utc>, reminder_time: NaiveTime) -> NaiveDate {
    let today = now.with_timezone(&tz).date_naive();
    if combine_date_due(tz, today, reminder_time) > now {
        today
    } else {
        today + Duration::days(1)
    }
}

/// Автоматически вычислить дату якоря нового расписания при смене `cycle_days` без явной даты:
/// 1) есть последняя принятая доза -> `last_taken_date + new_cycle_days` (если в прошлом -> ближайшая будущая);
/// 2) иначе, если есть ближайшая будущая плановая доза -> её дата;
/// 3) иначе -> сегодня или завтра (если `reminder_time` уже прошёл).
pub fn compute_cycle_anchor(
    tz: Tz,
    now: DateTime<Utc>,
    reminder_time: NaiveTime,
    new_cycle_days: i32,
    last_taken_at: Option<DateTime<Utc>>,
    next_planned_due: Option<DateTime<Utc>>,
) -> NaiveDate {
    let step = Duration::days(new_cycle_days.max(1) as i64);
    if let Some(last_taken) = last_taken_at {
        let candidate = last_taken.with_timezone(&tz).date_naive() + step;
        if combine_date_due(tz, candidate, reminder_time) > now {
            return candidate;
        }
        return next_upcoming_date(tz, now, reminder_time);
    }
    if let Some(next_planned) = next_planned_due {
        if next_planned > now {
            return next_planned.with_timezone(&tz).date_naive();
        }
    }
    next_upcoming_date(tz, now, reminder_time)
}

/// Вычислить стартовую дату при автоматическом возобновлении по `resume_at`
/// (вызывается, когда `today_in_tz >= resume_at`). Никогда не возвращает прошлые дни.
pub fn compute_auto_resume_date(
    tz: Tz,
    now: DateTime<Utc>,
    reminder_time: NaiveTime,
    resume_at: NaiveDate,
) -> NaiveDate {
    let today = now.with_timezone(&tz).date_naive();
    if resume_at >= today {
        // Наступила ровно запланированная дата: если окно напоминания (12ч) ещё не упущено,
        // начинаем прямо сегодня; если сервер включился глубокой ночью после утреннего слота — завтра.
        let today_due = combine_date_due(tz, today, reminder_time);
        if today_due >= now - Duration::hours(12) {
            today
        } else {
            today + Duration::days(1)
        }
    } else {
        // `resume_at` оказался в прошлом (например, сервер был выключен несколько дней):
        // прошлые дозы не создаём — стартуем с ближайшего не прошедшего слота.
        next_upcoming_date(tz, now, reminder_time)
    }
}

/// Все плановые даты приёма от старта назначения до `until` включительно,
/// шагая по календарным дням `NaiveDate` (без дрейфа на переходах DST).
/// Если задан `not_before`, слоты строго раньше `not_before` не возвращаются.
pub fn iter_due_dates(
    tz: Tz,
    start_at: DateTime<Utc>,
    reminder_time: NaiveTime,
    cycle_days: i32,
    until: DateTime<Utc>,
    not_before: Option<DateTime<Utc>>,
) -> Vec<DateTime<Utc>> {
    let mut dates = Vec::new();
    let step_days = cycle_days.max(1) as i64;
    let step = Duration::days(step_days);
    let mut local_date = start_at.with_timezone(&tz).date_naive();

    // Быстрый прыжок к нижней границе `not_before`, чтобы не перебирать годы вхолостую.
    if let Some(min_dt) = not_before {
        let min_date = min_dt.with_timezone(&tz).date_naive();
        if local_date < min_date {
            let diff_days = (min_date - local_date).num_days();
            let skips = (diff_days / step_days).saturating_sub(1);
            local_date += Duration::days(skips * step_days);
        }
    }

    loop {
        let due = combine_date_due(tz, local_date, reminder_time);
        if due > until {
            break;
        }
        if not_before.is_none_or(|min| due >= min) {
            dates.push(due);
        }
        local_date += step;
    }
    dates
}

/// Информация об автоматически возобновлённом сезонном лечении (для уведомления в Telegram).
#[derive(Debug, Clone)]
pub struct AutoResumedTreatment {
    pub treatment: Treatment,
    pub dog_name: String,
    pub household_id: i32,
    pub next_due_at: Option<DateTime<Utc>>,
}

/// Автоматически возобновить все выключенные лечения, у которых наступила локальная дата `resume_at`.
pub async fn auto_resume_due_treatments(
    pool: &PgPool,
    tz: Tz,
    horizon_days: i64,
    household_id: Option<i32>,
) -> Result<Vec<AutoResumedTreatment>, sqlx::Error> {
    auto_resume_due_treatments_at(pool, tz, Utc::now(), horizon_days, household_id).await
}

/// То же, с явным `now` (удобно для детерминированных тестов).
pub async fn auto_resume_due_treatments_at(
    pool: &PgPool,
    tz: Tz,
    now: DateTime<Utc>,
    horizon_days: i64,
    household_id: Option<i32>,
) -> Result<Vec<AutoResumedTreatment>, sqlx::Error> {
    let today = now.with_timezone(&tz).date_naive();
    let mut tx = pool.begin().await?;

    let rows = sqlx::query_as::<_, Treatment>(
        "SELECT t.* \
         FROM treatments t \
         JOIN dogs g ON g.id = t.dog_id \
         WHERE t.active = FALSE \
           AND t.resume_at IS NOT NULL \
           AND t.resume_at <= $1 \
           AND ($2::int IS NULL OR g.household_id = $2) \
         ORDER BY t.id \
         FOR UPDATE OF t SKIP LOCKED",
    )
    .bind(today)
    .bind(household_id)
    .fetch_all(&mut *tx)
    .await?;

    if rows.is_empty() {
        tx.commit().await?;
        return Ok(Vec::new());
    }

    let mut resumed = Vec::with_capacity(rows.len());
    for t in rows {
        let Some(resume_at) = t.resume_at else {
            continue;
        };
        let anchor_date = compute_auto_resume_date(tz, now, t.reminder_time, resume_at);
        let anchor_start = combine_date_due(tz, anchor_date, t.reminder_time);

        let updated = sqlx::query_as::<_, Treatment>(
            "UPDATE treatments \
             SET active = TRUE, paused_at = NULL, resume_at = NULL, \
                 start_at = $2, updated_at = now() \
             WHERE id = $1 RETURNING *",
        )
        .bind(t.id)
        .bind(anchor_start)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query(
            "DELETE FROM doses WHERE treatment_id = $1 AND status IN ('planned', 'reminded')",
        )
        .bind(updated.id)
        .execute(&mut *tx)
        .await?;

        insert_missing_doses_for_treatment(&mut tx, tz, &updated, now, horizon_days, anchor_start)
            .await?;

        let (dog_name, hh_id): (String, i32) =
            sqlx::query_as("SELECT name, household_id FROM dogs WHERE id = $1")
                .bind(updated.dog_id)
                .fetch_one(&mut *tx)
                .await?;

        let next_due_at: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT MIN(due_at) FROM doses \
             WHERE treatment_id = $1 AND status IN ('planned', 'reminded')",
        )
        .bind(updated.id)
        .fetch_one(&mut *tx)
        .await?;

        resumed.push(AutoResumedTreatment {
            treatment: updated,
            dog_name,
            household_id: hh_id,
            next_due_at,
        });
    }

    tx.commit().await?;
    Ok(resumed)
}

/// Догенерировать недостающие плановые дозы одного назначения батчом с `ON CONFLICT DO NOTHING`.
async fn insert_missing_doses_for_treatment(
    conn: &mut PgConnection,
    tz: Tz,
    treatment: &Treatment,
    now: DateTime<Utc>,
    horizon_days: i64,
    not_before: DateTime<Utc>,
) -> Result<u64, sqlx::Error> {
    let until = now + Duration::days(horizon_days);

    // Слот отложенной дозы — её исходная дата (original_due_at), а не новая.
    // Также сравниваем по календарной дате в `tz`, чтобы смена времени приёма в день уже
    // отмеченной/напомненной дозы не породила дубликат на те же сутки.
    let existing: Vec<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT COALESCE(original_due_at, due_at) FROM doses \
         WHERE treatment_id = $1 AND NOT unscheduled \
           AND COALESCE(original_due_at, due_at) <= $2",
    )
    .bind(treatment.id)
    .bind(until)
    .fetch_all(&mut *conn)
    .await?;

    let mut existing_utc: HashSet<DateTime<Utc>> = HashSet::with_capacity(existing.len());
    let mut existing_dates: HashSet<NaiveDate> = HashSet::with_capacity(existing.len());
    for dt in existing {
        existing_utc.insert(dt);
        existing_dates.insert(dt.with_timezone(&tz).date_naive());
    }

    let mut new_dues = Vec::new();
    let mut new_keys = Vec::new();
    for due in iter_due_dates(
        tz,
        treatment.start_at,
        treatment.reminder_time,
        treatment.cycle_days,
        until,
        Some(not_before),
    ) {
        let local_date = due.with_timezone(&tz).date_naive();
        if !existing_utc.contains(&due) && !existing_dates.contains(&local_date) {
            new_dues.push(due);
            new_keys.push(generate_api_key());
        }
    }

    if new_dues.is_empty() {
        return Ok(0);
    }

    let result = sqlx::query(
        "INSERT INTO doses (treatment_id, due_at, status, api_key) \
         SELECT $1, due, 'planned'::dosestatus, key \
         FROM UNNEST($2::timestamptz[], $3::varchar[]) AS v(due, key) \
         ON CONFLICT DO NOTHING",
    )
    .bind(treatment.id)
    .bind(&new_dues)
    .bind(&new_keys)
    .execute(&mut *conn)
    .await?;

    Ok(result.rows_affected())
}

/// Синхронизировать незавершённые дозы при создании или редактировании назначения.
/// Выполняется внутри транзакции вызывающего (строка `treatments` уже заблокирована `FOR UPDATE`).
/// Возвращает актуальный `Treatment` (может обновить `start_at` при авто-якоре смены цикла).
pub async fn reconcile_treatment_doses(
    tx: &mut Transaction<'_, Postgres>,
    tz: Tz,
    now: DateTime<Utc>,
    horizon_days: i64,
    old: Option<&Treatment>,
    new: &Treatment,
    explicit_start_changed: bool,
) -> Result<Treatment, sqlx::Error> {
    let today = now.with_timezone(&tz).date_naive();
    let floor_today = start_of_local_day(tz, today);

    // Создание нового назначения.
    let Some(old) = old else {
        if new.active {
            insert_missing_doses_for_treatment(tx, tz, new, now, horizon_days, floor_today).await?;
        }
        return Ok(new.clone());
    };

    // Постановка на паузу или сохранение в состоянии паузы: убираем все незавершённые дозы.
    if !new.active {
        sqlx::query(
            "DELETE FROM doses WHERE treatment_id = $1 AND status IN ('planned', 'reminded')",
        )
        .bind(new.id)
        .execute(&mut **tx)
        .await?;
        return Ok(new.clone());
    }

    // Реактивация (false -> true): сбрасываем возможные старые хвосты и строим сетку от нового якоря.
    if !old.active {
        sqlx::query(
            "DELETE FROM doses WHERE treatment_id = $1 AND status IN ('planned', 'reminded')",
        )
        .bind(new.id)
        .execute(&mut **tx)
        .await?;
        insert_missing_doses_for_treatment(tx, tz, new, now, horizon_days, floor_today).await?;
        return Ok(new.clone());
    }

    // Активное -> Активное: разбираем, что именно изменилось.
    let cycle_changed = old.cycle_days != new.cycle_days;
    let start_changed = explicit_start_changed
        && (old.start_at.with_timezone(&tz).date_naive()
            != new.start_at.with_timezone(&tz).date_naive());
    let time_changed = old.reminder_time != new.reminder_time;
    let meta_changed = old.name != new.name
        || old.kind != new.kind
        || old.category != new.category
        || old.dose_label != new.dose_label
        || old.instructions != new.instructions
        || old.clinic != new.clinic;

    if cycle_changed || start_changed {
        let mut effective = new.clone();
        if cycle_changed && !start_changed {
            let last_taken: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT MAX(COALESCE(taken_at, due_at)) FROM doses \
                 WHERE treatment_id = $1 AND status = 'taken'",
            )
            .bind(new.id)
            .fetch_one(&mut **tx)
            .await?;

            let next_planned: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT MIN(due_at) FROM doses \
                 WHERE treatment_id = $1 AND status IN ('planned', 'reminded') AND due_at > $2",
            )
            .bind(new.id)
            .bind(now)
            .fetch_one(&mut **tx)
            .await?;

            let anchor_date = compute_cycle_anchor(
                tz,
                now,
                new.reminder_time,
                new.cycle_days,
                last_taken,
                next_planned,
            );
            let anchor_start = combine_date_due(tz, anchor_date, new.reminder_time);
            effective = sqlx::query_as::<_, Treatment>(
                "UPDATE treatments SET start_at = $2, updated_at = now() \
                 WHERE id = $1 RETURNING *",
            )
            .bind(new.id)
            .bind(anchor_start)
            .fetch_one(&mut **tx)
            .await?;
        }

        // По решению владельца: при смене цикла или даты старта сбрасываем всё незавершённое
        // расписание (включая отложенные дозы) и строим сетку заново.
        sqlx::query(
            "DELETE FROM doses WHERE treatment_id = $1 AND status IN ('planned', 'reminded')",
        )
        .bind(effective.id)
        .execute(&mut **tx)
        .await?;

        insert_missing_doses_for_treatment(tx, tz, &effective, now, horizon_days, floor_today)
            .await?;
        return Ok(effective);
    }

    if time_changed {
        #[derive(sqlx::FromRow)]
        struct ShiftableDose {
            id: i32,
            due_at: DateTime<Utc>,
            original_due_at: Option<DateTime<Utc>>,
            status: DoseStatus,
        }

        // Меняем только время суток in-place: сохраняем dose.id (UID для iCal), инкрементируем sequence.
        let rows = sqlx::query_as::<_, ShiftableDose>(
            "SELECT id, due_at, original_due_at, status FROM doses \
             WHERE treatment_id = $1 AND status IN ('planned', 'reminded') AND NOT unscheduled \
             ORDER BY due_at",
        )
        .bind(new.id)
        .fetch_all(&mut **tx)
        .await?;

        for row in rows {
            if let Some(orig) = row.original_due_at {
                // У отложенной дозы двигаем исходный слот `original_due_at` на новое время того же дня,
                // чтобы генератор не создал дубль, не трогая перенесённую дату `due_at`.
                let orig_date = orig.with_timezone(&tz).date_naive();
                let new_orig = combine_date_due(tz, orig_date, new.reminder_time);
                sqlx::query(
                    "UPDATE doses \
                     SET original_due_at = NULLIF($2, due_at), \
                         sequence = sequence + 1, updated_at = now() \
                     WHERE id = $1",
                )
                .bind(row.id)
                .bind(new_orig)
                .execute(&mut **tx)
                .await?;
            } else if row.status == DoseStatus::Planned && row.due_at > now {
                let local_date = row.due_at.with_timezone(&tz).date_naive();
                let new_due = combine_date_due(tz, local_date, new.reminder_time);
                sqlx::query(
                    "UPDATE doses \
                     SET due_at = $2, sequence = sequence + 1, updated_at = now() \
                     WHERE id = $1",
                )
                .bind(row.id)
                .bind(new_due)
                .execute(&mut **tx)
                .await?;
            } else if meta_changed {
                sqlx::query(
                    "UPDATE doses SET sequence = sequence + 1, updated_at = now() WHERE id = $1",
                )
                .bind(row.id)
                .execute(&mut **tx)
                .await?;
            }
        }

        insert_missing_doses_for_treatment(tx, tz, new, now, horizon_days, floor_today).await?;
        return Ok(new.clone());
    }

    if meta_changed {
        // Только метаданные: дозы не пересоздаём, лишь поднимаем SEQUENCE и LAST-MODIFIED для iCal.
        sqlx::query(
            "UPDATE doses SET sequence = sequence + 1, updated_at = now() \
             WHERE treatment_id = $1 AND status IN ('planned', 'reminded')",
        )
        .bind(new.id)
        .execute(&mut **tx)
        .await?;
    }

    Ok(new.clone())
}

/// Догенерировать будущие дозы на горизонте `horizon_days` для активных назначений
/// (опционально ограничив одной семьёй). Предварительно проверяет авто-возобновление по `resume_at`.
pub async fn ensure_future_doses(
    pool: &PgPool,
    tz: Tz,
    horizon_days: i64,
    household_id: Option<i32>,
) -> Result<u64, sqlx::Error> {
    let _ = auto_resume_due_treatments(pool, tz, horizon_days, household_id).await?;

    let now = Utc::now();
    let floor_today = start_of_local_day(tz, now.with_timezone(&tz).date_naive());

    let treatments = sqlx::query_as::<_, Treatment>(
        "SELECT t.* \
         FROM treatments t \
         JOIN dogs g ON g.id = t.dog_id \
         WHERE t.active = TRUE \
           AND ($1::int IS NULL OR g.household_id = $1) \
         ORDER BY t.id",
    )
    .bind(household_id)
    .fetch_all(pool)
    .await?;

    let mut conn = pool.acquire().await?;
    let mut created: u64 = 0;
    for t in &treatments {
        created +=
            insert_missing_doses_for_treatment(&mut conn, tz, t, now, horizon_days, floor_today)
                .await?;
    }
    Ok(created)
}

// Колонки назначения/собаки берём через явный флаг снимка `d.snapshot_at IS NOT NULL`:
// как только доза отмечена принятой или отвязана при удалении назначения, её история
// замораживается (даже NULL-поля снимка не подменяются последующими правками treatments).
pub(crate) const DETAIL_SELECT: &str = "SELECT \
    d.id AS dose_id, d.treatment_id AS dose_treatment_id, d.due_at, d.status, d.api_key, \
    d.reminded_at, d.escalation_level, d.last_escalated_at, \
    d.taken_at, d.confirmed_by_member_id, d.note, d.clinic AS dose_clinic, \
    d.original_due_at, d.unscheduled, d.snapshot_at, d.sequence, \
    d.updated_at AS dose_updated_at, d.created_at AS dose_created_at, \
    t.active AS treatment_active, \
    CASE WHEN d.snapshot_at IS NOT NULL THEN d.treatment_name ELSE t.name         END AS eff_name, \
    CASE WHEN d.snapshot_at IS NOT NULL THEN d.kind           ELSE t.kind         END AS eff_kind, \
    CASE WHEN d.snapshot_at IS NOT NULL THEN d.category       ELSE t.category     END AS eff_category, \
    CASE WHEN d.snapshot_at IS NOT NULL THEN d.dose_label     ELSE t.dose_label   END AS eff_dose_label, \
    CASE WHEN d.snapshot_at IS NOT NULL THEN d.instructions   ELSE t.instructions END AS eff_instructions, \
    CASE WHEN d.snapshot_at IS NOT NULL THEN d.cycle_days     ELSE t.cycle_days   END AS eff_cycle_days, \
    CASE WHEN d.snapshot_at IS NOT NULL THEN d.clinic         ELSE t.clinic       END AS eff_clinic, \
    CASE WHEN d.snapshot_at IS NOT NULL THEN d.dog_name       ELSE g.name         END AS eff_dog_name, \
    CASE WHEN d.snapshot_at IS NOT NULL THEN d.dog_id         ELSE t.dog_id       END AS eff_dog_id, \
    CASE WHEN d.snapshot_at IS NOT NULL THEN d.household_id   ELSE g.household_id END AS eff_household_id \
    FROM doses d \
    LEFT JOIN treatments t ON t.id = d.treatment_id \
    LEFT JOIN dogs g ON g.id = t.dog_id";

pub(crate) fn row_to_detail(row: &PgRow) -> Result<DoseDetail, sqlx::Error> {
    let dose = Dose {
        id: row.try_get("dose_id")?,
        treatment_id: row.try_get("dose_treatment_id")?,
        due_at: row.try_get("due_at")?,
        status: row.try_get("status")?,
        api_key: row.try_get("api_key")?,
        reminded_at: row.try_get("reminded_at")?,
        escalation_level: row.try_get("escalation_level")?,
        last_escalated_at: row.try_get("last_escalated_at")?,
        taken_at: row.try_get("taken_at")?,
        confirmed_by_member_id: row.try_get("confirmed_by_member_id")?,
        note: row.try_get("note")?,
        clinic: row.try_get("dose_clinic")?,
        original_due_at: row.try_get("original_due_at")?,
        unscheduled: row.try_get("unscheduled")?,
        snapshot_at: row.try_get("snapshot_at")?,
        sequence: row.try_get("sequence")?,
        updated_at: row.try_get("dose_updated_at")?,
        created_at: row.try_get("dose_created_at")?,
    };
    Ok(DoseDetail {
        treatment_active: row.try_get("treatment_active")?,
        name: row
            .try_get::<Option<String>, _>("eff_name")?
            .unwrap_or_default(),
        kind: row.try_get("eff_kind")?,
        category: row.try_get("eff_category")?,
        dose_label: row.try_get("eff_dose_label")?,
        instructions: row.try_get("eff_instructions")?,
        cycle_days: row.try_get("eff_cycle_days")?,
        clinic: row.try_get("eff_clinic")?,
        dog_name: row.try_get("eff_dog_name")?,
        dog_id: row.try_get("eff_dog_id")?,
        household_id: row.try_get("eff_household_id")?,
        dose,
    })
}

/// Снять снимок настроек назначения и собаки в дозу и зафиксировать `snapshot_at`.
/// Идемпотентно: условие `doses.snapshot_at IS NULL` гарантирует, что уже снятый снимок
/// (включая поля, бывшие NULL в момент приёма) никогда не будет перезаписан.
pub async fn snapshot_treatment_into_dose<'e, E: PgExecutor<'e>>(
    executor: E,
    dose_id: i32,
) -> Result<(), sqlx::Error> {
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
         WHERE doses.id = $1 \
           AND t.id = doses.treatment_id \
           AND doses.snapshot_at IS NULL",
    )
    .bind(dose_id)
    .execute(executor)
    .await?;
    Ok(())
}

pub async fn get_household_for_telegram(
    pool: &PgPool,
    telegram_user_id: i64,
) -> Result<Option<Household>, sqlx::Error> {
    sqlx::query_as::<_, Household>(
        "SELECT h.* FROM households h \
         JOIN family_members m ON m.household_id = h.id \
         WHERE m.telegram_user_id = $1 LIMIT 1",
    )
    .bind(telegram_user_id)
    .fetch_optional(pool)
    .await
}

/// Дозы семьи, которые скоро нужно принять (статусы planned/reminded).
pub async fn get_due_for_household(
    pool: &PgPool,
    household_id: i32,
    lookahead: Duration,
) -> Result<Vec<DoseDetail>, sqlx::Error> {
    let cutoff = Utc::now() + lookahead;
    let sql = format!(
        "{DETAIL_SELECT} WHERE t.active = true AND g.household_id = $1 \
         AND d.status IN ('planned', 'reminded') AND d.due_at <= $2 ORDER BY d.due_at"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(household_id)
        .bind(cutoff)
        .fetch_all(pool)
        .await?;
    rows.iter().map(row_to_detail).collect()
}

/// Результат попытки отметить дозу принятой.
#[derive(Debug, Clone)]
pub enum MarkTakenResult {
    /// Доза переведена в `taken` и снимок зафиксирован.
    Marked(Dose),
    /// Доза уже была отмечена ранее (идемпотентный ответ, `taken_at` не перезаписан).
    AlreadyTaken(Dose),
    /// Назначение выключено или удалено — непринятый приём отменён.
    InactiveTreatment,
    /// Доза не найдена, ключ неверный или пользователь из другой семьи.
    NotFound,
}

/// Отметить дозу принятой по Telegram-пользователю (с проверкой семьи, активности и идемпотентности).
pub async fn mark_taken(
    pool: &PgPool,
    dose_id: i32,
    telegram_user_id: i64,
    note: Option<&str>,
) -> Result<MarkTakenResult, sqlx::Error> {
    let mut tx = pool.begin().await?;

    let member = sqlx::query_as::<_, FamilyMember>(
        "SELECT * FROM family_members WHERE telegram_user_id = $1",
    )
    .bind(telegram_user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(member) = member else {
        return Ok(MarkTakenResult::NotFound);
    };

    let row = sqlx::query(
        "SELECT d.status, t.active AS treatment_active, \
                COALESCE(g.household_id, d.household_id) AS eff_household_id \
         FROM doses d \
         LEFT JOIN treatments t ON t.id = d.treatment_id \
         LEFT JOIN dogs g ON g.id = t.dog_id \
         WHERE d.id = $1 \
         FOR UPDATE OF d",
    )
    .bind(dose_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(row) = row else {
        return Ok(MarkTakenResult::NotFound);
    };

    let eff_household: Option<i32> = row.try_get("eff_household_id")?;
    if eff_household != Some(member.household_id) {
        return Ok(MarkTakenResult::NotFound);
    }

    let status: DoseStatus = row.try_get("status")?;
    if status == DoseStatus::Taken {
        let dose = sqlx::query_as::<_, Dose>("SELECT * FROM doses WHERE id = $1")
            .bind(dose_id)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(MarkTakenResult::AlreadyTaken(dose));
    }

    let treatment_active: Option<bool> = row.try_get("treatment_active")?;
    if treatment_active != Some(true) {
        return Ok(MarkTakenResult::InactiveTreatment);
    }

    sqlx::query(
        "UPDATE doses SET \
            status = 'taken', \
            taken_at = now(), \
            confirmed_by_member_id = $2, \
            note = COALESCE($3, note), \
            sequence = sequence + 1, \
            updated_at = now() \
         WHERE id = $1 AND status <> 'taken'",
    )
    .bind(dose_id)
    .bind(member.id)
    .bind(note)
    .execute(&mut *tx)
    .await?;

    snapshot_treatment_into_dose(&mut *tx, dose_id).await?;
    let dose = sqlx::query_as::<_, Dose>("SELECT * FROM doses WHERE id = $1")
        .bind(dose_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(MarkTakenResult::Marked(dose))
}

/// Отметить дозу принятой по per-dose api_key (ссылка из календаря), идемпотентно и с проверкой `t.active`.
pub async fn mark_taken_by_api_key(
    pool: &PgPool,
    dose_id: i32,
    api_key: &str,
    note: Option<&str>,
) -> Result<MarkTakenResult, sqlx::Error> {
    let mut tx = pool.begin().await?;

    let row = sqlx::query(
        "SELECT d.status, t.active AS treatment_active \
         FROM doses d \
         LEFT JOIN treatments t ON t.id = d.treatment_id \
         WHERE d.id = $1 AND d.api_key = $2 \
         FOR UPDATE OF d",
    )
    .bind(dose_id)
    .bind(api_key)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(row) = row else {
        return Ok(MarkTakenResult::NotFound);
    };

    let status: DoseStatus = row.try_get("status")?;
    if status == DoseStatus::Taken {
        let dose = sqlx::query_as::<_, Dose>("SELECT * FROM doses WHERE id = $1")
            .bind(dose_id)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(MarkTakenResult::AlreadyTaken(dose));
    }

    let treatment_active: Option<bool> = row.try_get("treatment_active")?;
    if treatment_active != Some(true) {
        return Ok(MarkTakenResult::InactiveTreatment);
    }

    sqlx::query(
        "UPDATE doses SET \
            status = 'taken', \
            taken_at = now(), \
            note = COALESCE($2, note), \
            sequence = sequence + 1, \
            updated_at = now() \
         WHERE id = $1 AND status <> 'taken'",
    )
    .bind(dose_id)
    .bind(note)
    .execute(&mut *tx)
    .await?;

    snapshot_treatment_into_dose(&mut *tx, dose_id).await?;
    let dose = sqlx::query_as::<_, Dose>("SELECT * FROM doses WHERE id = $1")
        .bind(dose_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(MarkTakenResult::Marked(dose))
}

/// Одна доза с деталями назначения и собаки. None — дозы нет.
pub async fn get_dose_detail(
    pool: &PgPool,
    dose_id: i32,
) -> Result<Option<DoseDetail>, sqlx::Error> {
    let sql = format!("{DETAIL_SELECT} WHERE d.id = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(dose_id)
        .fetch_optional(pool)
        .await?;
    row.as_ref().map(row_to_detail).transpose()
}

/// Допуск на расхождение часов клиента и сервера в проверке «не в будущем».
const CLOCK_SKEW_MINUTES: i64 = 5;

/// Отложить приём можно только на будущее: окно напоминаний смотрит вперёд от
/// текущего момента, и доза, перенесённая в прошлое, осталась бы без напоминания.
pub fn validate_postpone_target(
    new_due: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<(), &'static str> {
    if new_due <= now {
        return Err("Отложить приём можно только на будущее время");
    }
    Ok(())
}

/// Фактический приём не может быть в будущем (с небольшим допуском на часы клиента).
pub fn validate_taken_at(taken_at: DateTime<Utc>, now: DateTime<Utc>) -> Result<(), &'static str> {
    if taken_at > now + Duration::minutes(CLOCK_SKEW_MINUTES) {
        return Err("Время приёма не может быть в будущем");
    }
    Ok(())
}

/// Дата приёма, отложенного на `days` дней, с сохранением локального времени
/// приёма. Просроченный приём сдвигаем от сегодняшнего дня — иначе «на завтра»
/// могло бы так и остаться в прошлом.
pub fn postponed_due(
    tz: Tz,
    due_at: DateTime<Utc>,
    now: DateTime<Utc>,
    days: i64,
) -> DateTime<Utc> {
    let due_local = due_at.with_timezone(&tz);
    let base = due_local
        .date_naive()
        .max(now.with_timezone(&tz).date_naive());
    local_to_utc(tz, (base + Duration::days(days)).and_time(due_local.time()))
}

/// Отложить приём на `new_due`. Доза снова становится запланированной: статус и
/// эскалация сбрасываются, чтобы шедулер заново напомнил к новой дате. Исходный
/// слот расписания запоминается при первом переносе и очищается, если приём
/// вернули ровно на него. `expected_due` — защита от двойного переноса.
/// None — дозы нет, она уже принята, назначение выключено или дата изменилась.
pub async fn postpone_dose(
    pool: &PgPool,
    dose_id: i32,
    new_due: DateTime<Utc>,
    note: Option<&str>,
    expected_due: Option<DateTime<Utc>>,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar(
        "UPDATE doses SET \
            original_due_at   = NULLIF(COALESCE(original_due_at, due_at), $2), \
            due_at            = $2, \
            status            = 'planned', \
            reminded_at       = NULL, \
            escalation_level  = 0, \
            last_escalated_at = NULL, \
            note              = COALESCE($3, note), \
            sequence          = sequence + 1, \
            updated_at        = now() \
         WHERE id = $1 AND status <> 'taken' \
           AND EXISTS ( \
               SELECT 1 FROM treatments t WHERE t.id = doses.treatment_id AND t.active = TRUE \
           ) \
           AND ($4::timestamptz IS NULL OR due_at = $4) \
         RETURNING id",
    )
    .bind(dose_id)
    .bind(new_due)
    .bind(note)
    .bind(expected_due)
    .fetch_optional(pool)
    .await
}

/// Добавить принятый приём вне расписания (задним числом): плановая дата совпадает
/// с фактической. Снимок назначения фиксируется сразу, как при отметке «принято».
/// None — назначение не найдено.
pub async fn add_unscheduled_taken(
    pool: &PgPool,
    treatment_id: i32,
    taken_at: DateTime<Utc>,
    member_id: Option<i32>,
    note: Option<&str>,
) -> Result<Option<i32>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let id: Option<i32> = sqlx::query_scalar(
        "INSERT INTO doses \
            (treatment_id, due_at, status, api_key, taken_at, confirmed_by_member_id, note, unscheduled) \
         SELECT t.id, $2, 'taken'::dosestatus, $3, $2, $4, $5, TRUE \
         FROM treatments t WHERE t.id = $1 \
         RETURNING id",
    )
    .bind(treatment_id)
    .bind(taken_at)
    .bind(generate_api_key())
    .bind(member_id)
    .bind(note)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(id) = id {
        snapshot_treatment_into_dose(&mut *tx, id).await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// Все активные напоминания (статус reminded) с деталями — для шага эскалации.
pub async fn get_reminded_doses(pool: &PgPool) -> Result<Vec<DoseDetail>, sqlx::Error> {
    let sql = format!(
        "{DETAIL_SELECT} WHERE t.active = true AND d.status = 'reminded' ORDER BY d.due_at"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .fetch_all(pool)
        .await?;
    rows.iter().map(row_to_detail).collect()
}

/// Члены семьи, подлежащие уведомлению, в порядке эскалации (0 — первым).
pub async fn ordered_notify_members(
    pool: &PgPool,
    household_id: i32,
) -> Result<Vec<FamilyMember>, sqlx::Error> {
    sqlx::query_as::<_, FamilyMember>(
        "SELECT * FROM family_members \
         WHERE household_id = $1 AND notify = TRUE AND telegram_user_id IS NOT NULL \
         ORDER BY escalation_order, id",
    )
    .bind(household_id)
    .fetch_all(pool)
    .await
}

/// Зафиксировать шаг эскалации: новый уровень и момент отправки.
pub async fn advance_escalation(
    pool: &PgPool,
    dose_id: i32,
    next_level: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE doses SET escalation_level = $2, last_escalated_at = now(), updated_at = now() \
         WHERE id = $1 AND status = 'reminded'",
    )
    .bind(dose_id)
    .bind(next_level)
    .execute(pool)
    .await?;
    Ok(())
}

/// Перевести дозу в missed (эскалация исчерпала всех членов семьи).
pub async fn mark_missed(pool: &PgPool, dose_id: i32) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE doses SET status = 'missed', sequence = sequence + 1, updated_at = now() \
         WHERE id = $1 AND status = 'reminded'",
    )
    .bind(dose_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Что делать с напоминанием на текущем тике эскалации.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscalationAction {
    /// Интервал ещё не вышел — ничего не делаем.
    Wait,
    /// Уведомить участника с этим индексом в списке эскалации и поднять уровень.
    Notify {
        member_index: usize,
        next_level: i32,
    },
    /// Список исчерпан — отметить дозу пропущенной.
    Missed,
}

/// Чистое правило эскалации: по текущему уровню/времени решает следующий шаг.
///
/// Уровни: 1 — отправлено первое напоминание участнику №0; ожидание
/// `first_delay` → повтор тому же участнику №0 (уровень 2); далее каждые `step`
/// минут уведомляется следующий участник по списку. Когда участники кончились —
/// доза переходит в missed.
pub fn next_escalation_action(
    level: i32,
    last_escalated_at: Option<DateTime<Utc>>,
    member_count: usize,
    now: DateTime<Utc>,
    first_delay_minutes: i64,
    step_minutes: i64,
) -> EscalationAction {
    if level < 1 {
        return EscalationAction::Wait;
    }
    let Some(last) = last_escalated_at else {
        return EscalationAction::Wait;
    };
    let required = if level == 1 {
        first_delay_minutes
    } else {
        step_minutes
    };
    if now - last < Duration::minutes(required) {
        return EscalationAction::Wait;
    }
    // Индекс участника для шага: уровень 1 -> повтор №0, уровень 2 -> №1, и т.д.
    let member_index = (level - 1) as usize;
    if member_index < member_count {
        EscalationAction::Notify {
            member_index,
            next_level: level + 1,
        }
    } else {
        EscalationAction::Missed
    }
}

/// Выбрать наступившие planned-дозы, готовые к первому напоминанию.
/// Нижняя граница расширена до 12 часов (вместо 5 минут), чтобы перезапуск сервера/прокси
/// не приводил к потере напоминаний (исторических «зомби»-доз в БД больше нет).
pub async fn get_ready_to_remind(
    pool: &PgPool,
    lookahead_minutes: i64,
) -> Result<Vec<DoseDetail>, sqlx::Error> {
    let now = Utc::now();
    let from = now - Duration::hours(12);
    let to = now + Duration::minutes(lookahead_minutes);
    let sql = format!(
        "{DETAIL_SELECT} WHERE t.active = true AND d.status = 'planned' \
         AND d.due_at >= $1 AND d.due_at <= $2 ORDER BY d.due_at"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(from)
        .bind(to)
        .fetch_all(pool)
        .await?;
    rows.iter().map(row_to_detail).collect()
}

/// Перевести одну дозу в `reminded` после успешной отправки первого напоминания.
pub async fn mark_dose_reminded(
    pool: &PgPool,
    dose_id: i32,
    now: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE doses \
         SET status = 'reminded', reminded_at = $2, \
             escalation_level = 1, last_escalated_at = $2, updated_at = now() \
         WHERE id = $1 AND status = 'planned'",
    )
    .bind(dose_id)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}
