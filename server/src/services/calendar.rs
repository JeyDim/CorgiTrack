use chrono::{Duration, Utc};
use chrono_tz::Tz;
use icalendar::{Calendar, Component, Event, EventLike};
use sqlx::PgPool;

use crate::models::{DoseDetail, DoseStatus, Household};
use crate::services::schedules::{ensure_future_doses, row_to_detail, DETAIL_SELECT};
use crate::util::generate_api_key;

/// Собрать iCal-ленту для семьи по её calendar_token. None, если токен не найден.
pub async fn build_ical(
    pool: &PgPool,
    tz: Tz,
    public_base_url: &str,
    token: &str,
) -> Result<Option<Vec<u8>>, sqlx::Error> {
    let household =
        sqlx::query_as::<_, Household>("SELECT * FROM households WHERE calendar_token = $1")
            .bind(token)
            .fetch_optional(pool)
            .await?;
    let Some(household) = household else {
        return Ok(None);
    };

    ensure_future_doses(pool, tz, 370, Some(household.id)).await?;

    let since = Utc::now() - Duration::days(30);
    // В календарь попадают только актуальные planned/reminded дозы активных лечений
    // и принятые (taken) дозы за последние 30 дней. Выключенные, missed и skipped исключены.
    let sql = format!(
        "{DETAIL_SELECT} \
         WHERE COALESCE(g.household_id, d.household_id) = $1 \
           AND d.due_at >= $2 \
           AND ( \
               (t.active = TRUE AND d.status IN ('planned', 'reminded')) \
               OR d.status = 'taken' \
           ) \
         ORDER BY d.due_at"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(household.id)
        .bind(since)
        .fetch_all(pool)
        .await?;
    let mut details: Vec<DoseDetail> = rows.iter().map(row_to_detail).collect::<Result<_, _>>()?;

    // Батчевый бэкфилл api_key для старых активных доз без ключа.
    let mut missing_ids = Vec::new();
    let mut missing_keys = Vec::new();
    for d in &mut details {
        if d.dose.status != DoseStatus::Taken && d.dose.api_key.is_none() {
            let key = generate_api_key();
            missing_ids.push(d.dose.id);
            missing_keys.push(key.clone());
            d.dose.api_key = Some(key);
        }
    }
    if !missing_ids.is_empty() {
        sqlx::query(
            "UPDATE doses AS d SET api_key = v.key \
             FROM UNNEST($1::int[], $2::varchar[]) AS v(id, key) \
             WHERE d.id = v.id AND d.api_key IS NULL",
        )
        .bind(&missing_ids)
        .bind(&missing_keys)
        .execute(pool)
        .await?;
    }

    let mut cal = Calendar::new();
    cal.name(&format!("{}: уход за собакой", household.name));

    for d in &details {
        let start = d.dose.due_at;
        let end = start + Duration::minutes(15);
        let mut event = Event::new();
        event
            .uid(&format!("dose-{}@corgitrack", d.dose.id))
            .summary(&format!(
                "{}: {}",
                d.dog_name.as_deref().unwrap_or(""),
                d.name
            ))
            .starts(start)
            .ends(end)
            .description(&event_description(public_base_url, d))
            .add_property("STATUS", "CONFIRMED")
            .add_property("SEQUENCE", d.dose.sequence.to_string())
            .add_property(
                "LAST-MODIFIED",
                d.dose.updated_at.format("%Y%m%dT%H%M%SZ").to_string(),
            );
        if d.dose.status != DoseStatus::Taken {
            event.add_property("URL", mark_taken_url(public_base_url, d.dose.id, key_of(d)));
        }
        cal.push(event.done());
    }

    Ok(Some(cal.to_string().into_bytes()))
}

fn key_of(d: &DoseDetail) -> &str {
    d.dose.api_key.as_deref().unwrap_or("")
}

/// Ссылка для отметки приёма по api_key (как в Python).
pub fn mark_taken_url(public_base_url: &str, dose_id: i32, api_key: &str) -> String {
    format!(
        "{}/api/doses/{}/taken?key={}",
        public_base_url.trim_end_matches('/'),
        dose_id,
        api_key
    )
}

/// Текст описания события календаря. Для уже принятых доз ссылку «Отметить прием» не добавляем.
pub fn event_description(public_base_url: &str, d: &DoseDetail) -> String {
    let mut parts = vec![format!("Статус: {}", d.dose.status.label())];
    if let Some(cycle_days) = d.cycle_days {
        parts.push(format!("Цикл: каждые {cycle_days} дн."));
    }
    if let Some(label) = &d.dose_label {
        parts.push(format!("Доза: {label}"));
    }
    if let Some(instructions) = &d.instructions {
        parts.push(instructions.clone());
    }
    if d.dose.status != DoseStatus::Taken {
        parts.push(format!(
            "Отметить прием: {}",
            mark_taken_url(public_base_url, d.dose.id, key_of(d))
        ));
        parts.push("Также можно подтвердить прием в Telegram-боте.".to_string());
    }
    parts.join("\n")
}
