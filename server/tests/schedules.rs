use chrono::{NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde::Deserialize;

use corgitrack::models::{Dose, DoseDetail, DoseStatus, PatchField, TreatmentKind};
use corgitrack::services::calendar::{event_description, mark_taken_url};
use corgitrack::services::schedules::{
    combine_due, compute_auto_resume_date, compute_cycle_anchor, iter_due_dates,
    next_escalation_action, next_upcoming_date, postponed_due, validate_postpone_target,
    validate_taken_at, EscalationAction,
};

fn astrakhan() -> Tz {
    "Europe/Astrakhan".parse().unwrap()
}

fn berlin() -> Tz {
    "Europe/Berlin".parse().unwrap()
}

fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
}

fn ymd(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn hm(h: u32, m: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(h, m, 0).unwrap()
}

#[test]
fn combine_due_uses_configured_local_timezone() {
    let due = combine_due(astrakhan(), at(2026, 5, 11, 0, 0), hm(9, 0));
    assert_eq!(due, at(2026, 5, 11, 5, 0));
}

#[test]
fn iter_due_dates_respects_cycle_days() {
    let dates = iter_due_dates(
        astrakhan(),
        at(2026, 5, 1, 0, 0),
        hm(9, 0),
        3,
        at(2026, 5, 8, 23, 59),
        None,
    );
    assert_eq!(
        dates,
        vec![
            at(2026, 5, 1, 5, 0),
            at(2026, 5, 4, 5, 0),
            at(2026, 5, 7, 5, 0)
        ]
    );
}

#[test]
fn iter_due_dates_keeps_local_time_across_dst_transitions() {
    // Весенний перевод в Берлине 29.03.2026: 09:00 CET = 08:00 UTC, 09:00 CEST = 07:00 UTC.
    let spring = iter_due_dates(
        berlin(),
        at(2026, 3, 28, 8, 0),
        hm(9, 0),
        1,
        at(2026, 3, 30, 12, 0),
        None,
    );
    assert_eq!(
        spring,
        vec![
            at(2026, 3, 28, 8, 0),
            at(2026, 3, 29, 7, 0),
            at(2026, 3, 30, 7, 0),
        ]
    );

    // Осенний перевод в Берлине 25.10.2026: 09:00 CEST = 07:00 UTC, 09:00 CET = 08:00 UTC.
    let fall = iter_due_dates(
        berlin(),
        at(2026, 10, 24, 7, 0),
        hm(9, 0),
        1,
        at(2026, 10, 26, 12, 0),
        None,
    );
    assert_eq!(
        fall,
        vec![
            at(2026, 10, 24, 7, 0),
            at(2026, 10, 25, 8, 0),
            at(2026, 10, 26, 8, 0),
        ]
    );
}

#[test]
fn iter_due_dates_respects_not_before_even_from_distant_start() {
    // Старт 2 года назад (2024-05-01), шаг 35 дней, not_before = 2026-04-01 00:00 местного (2026-03-31 20:00 UTC).
    // 2024-05-01 + 20*35d = 2026-04-01 (700 дней = 365 + 335).
    let dates = iter_due_dates(
        astrakhan(),
        at(2024, 5, 1, 5, 0),
        hm(9, 0),
        35,
        at(2026, 6, 1, 0, 0),
        Some(at(2026, 3, 31, 20, 0)),
    );
    assert_eq!(dates, vec![at(2026, 4, 1, 5, 0), at(2026, 5, 6, 5, 0)]);
}

#[test]
fn next_upcoming_date_switches_to_tomorrow_after_reminder_time() {
    // Астрахань UTC+4: 08:30 местного = 04:30 UTC (до 09:00) -> сегодня.
    assert_eq!(
        next_upcoming_date(astrakhan(), at(2026, 5, 1, 4, 30), hm(9, 0)),
        ymd(2026, 5, 1)
    );
    // 09:00 местного = 05:00 UTC (время уже наступило/прошло) -> завтра.
    assert_eq!(
        next_upcoming_date(astrakhan(), at(2026, 5, 1, 5, 0), hm(9, 0)),
        ymd(2026, 5, 2)
    );
}

#[test]
fn compute_cycle_anchor_handles_history_future_planned_and_fallback() {
    let now = at(2026, 5, 10, 6, 0); // 10:00 местного в Астрахани (после 09:00)

    // 1. Есть принятая доза 1 мая + новый цикл 28 дн. -> 29 мая.
    assert_eq!(
        compute_cycle_anchor(
            astrakhan(),
            now,
            hm(9, 0),
            28,
            Some(at(2026, 5, 1, 5, 0)),
            Some(at(2026, 6, 5, 5, 0)),
        ),
        ymd(2026, 5, 29)
    );

    // 2. Последняя принятая давно (1 марта + 28 дн. = 29 марта < now) -> ближайший будущий (завтра, 11 мая).
    assert_eq!(
        compute_cycle_anchor(
            astrakhan(),
            now,
            hm(9, 0),
            28,
            Some(at(2026, 3, 1, 5, 0)),
            None,
        ),
        ymd(2026, 5, 11)
    );

    // 3. Истории нет, но есть ближайшая будущая плановая доза (15 мая) -> сохраняем 15 мая.
    assert_eq!(
        compute_cycle_anchor(
            astrakhan(),
            now,
            hm(9, 0),
            28,
            None,
            Some(at(2026, 5, 15, 5, 0)),
        ),
        ymd(2026, 5, 15)
    );

    // 4. Нет ни истории, ни будущих доз -> ближайшая не прошедшая (завтра, 11 мая).
    assert_eq!(
        compute_cycle_anchor(astrakhan(), now, hm(9, 0), 28, None, None),
        ymd(2026, 5, 11)
    );
}

#[test]
fn compute_auto_resume_date_never_generates_past_days() {
    // 1 апреля, 00:05 местного (2026-03-31 20:05 UTC), resume_at = 2026-04-01 -> сегодня (1 апреля).
    assert_eq!(
        compute_auto_resume_date(
            astrakhan(),
            at(2026, 3, 31, 20, 5),
            hm(9, 0),
            ymd(2026, 4, 1),
        ),
        ymd(2026, 4, 1)
    );
    // 1 апреля, 10:00 местного (06:00 UTC), в пределах 12ч окна -> всё ещё 1 апреля.
    assert_eq!(
        compute_auto_resume_date(astrakhan(), at(2026, 4, 1, 6, 0), hm(9, 0), ymd(2026, 4, 1),),
        ymd(2026, 4, 1)
    );
    // 1 апреля, 22:00 местного (18:00 UTC), окно 12ч от 09:00 прошло -> 2 апреля.
    assert_eq!(
        compute_auto_resume_date(
            astrakhan(),
            at(2026, 4, 1, 18, 0),
            hm(9, 0),
            ymd(2026, 4, 1),
        ),
        ymd(2026, 4, 2)
    );
    // resume_at в прошлом (1 апреля), а сервер поднялся 5 апреля в 08:00 местного -> 5 апреля (без 1..4).
    assert_eq!(
        compute_auto_resume_date(astrakhan(), at(2026, 4, 5, 4, 0), hm(9, 0), ymd(2026, 4, 1),),
        ymd(2026, 4, 5)
    );
    // 5 апреля в 10:00 местного -> 6 апреля.
    assert_eq!(
        compute_auto_resume_date(astrakhan(), at(2026, 4, 5, 6, 0), hm(9, 0), ymd(2026, 4, 1),),
        ymd(2026, 4, 6)
    );
}

#[test]
fn patch_field_distinguishes_missing_null_and_value() {
    #[derive(Debug, Deserialize)]
    struct SamplePatch {
        #[serde(default)]
        label: PatchField<String>,
        #[serde(default)]
        date: PatchField<NaiveDate>,
    }

    let p_missing: SamplePatch = serde_json::from_str("{}").unwrap();
    assert_eq!(p_missing.label, PatchField::Missing);
    assert_eq!(p_missing.date, PatchField::Missing);
    assert_eq!(
        p_missing.label.apply_trimmed(Some("old".to_string())),
        Some("old".to_string())
    );

    let p_null: SamplePatch = serde_json::from_str(r#"{"label": null, "date": null}"#).unwrap();
    assert_eq!(p_null.label, PatchField::Null);
    assert_eq!(p_null.date, PatchField::Null);
    assert_eq!(p_null.label.apply_trimmed(Some("old".to_string())), None);
    assert_eq!(p_null.date.apply_to(Some(ymd(2026, 4, 1))), None);

    let p_val: SamplePatch =
        serde_json::from_str(r#"{"label": "  1 таб. ", "date": "2026-04-01"}"#).unwrap();
    assert_eq!(p_val.label.apply_trimmed(None), Some("1 таб.".to_string()));
    assert_eq!(p_val.date.apply_to(None), Some(ymd(2026, 4, 1)));

    let p_blank: SamplePatch = serde_json::from_str(r#"{"label": "   "}"#).unwrap();
    assert_eq!(p_blank.label.apply_trimmed(Some("old".to_string())), None);
}

#[test]
fn calendar_description_contains_api_mark_link_only_for_unconfirmed() {
    let base = "https://corgi.example";
    let detail = sample_detail(DoseStatus::Planned);

    let url = mark_taken_url(base, 42, "secret-key-123456789");
    let description = event_description(base, &detail);

    assert_eq!(
        url,
        "https://corgi.example/api/doses/42/taken?key=secret-key-123456789"
    );
    assert!(description.contains(&format!("Отметить прием: {url}")));

    let taken_detail = sample_detail(DoseStatus::Taken);
    let taken_desc = event_description(base, &taken_detail);
    assert!(!taken_desc.contains("Отметить прием:"));
    assert!(!taken_desc.contains("Telegram-боте"));
}

#[test]
fn escalation_waits_until_first_delay_then_reasks_primary() {
    let t0 = at(2026, 5, 1, 9, 0);
    // level 1 = первое напоминание отправлено №0; до 30 минут — ждём.
    assert_eq!(
        next_escalation_action(1, Some(t0), 2, at(2026, 5, 1, 9, 29), 30, 5),
        EscalationAction::Wait
    );
    // ровно 30 минут — повтор тому же участнику №0.
    assert_eq!(
        next_escalation_action(1, Some(t0), 2, at(2026, 5, 1, 9, 30), 30, 5),
        EscalationAction::Notify {
            member_index: 0,
            next_level: 2
        }
    );
}

#[test]
fn escalation_steps_to_next_member_then_missed() {
    let t1 = at(2026, 5, 1, 9, 30); // момент повторного вопроса №0
                                    // через 5 минут после повтора — следующий по списку (№1, жена).
    assert_eq!(
        next_escalation_action(2, Some(t1), 2, at(2026, 5, 1, 9, 35), 30, 5),
        EscalationAction::Notify {
            member_index: 1,
            next_level: 3
        }
    );
    // участники кончились (их всего 2) — доза пропущена.
    let t2 = at(2026, 5, 1, 9, 35);
    assert_eq!(
        next_escalation_action(3, Some(t2), 2, at(2026, 5, 1, 9, 40), 30, 5),
        EscalationAction::Missed
    );
}

#[test]
fn escalation_noop_without_state() {
    let now = at(2026, 5, 1, 9, 40);
    // уровень 0 (ещё не уведомляли) и отсутствие отметки времени — ничего не делаем.
    assert_eq!(
        next_escalation_action(0, Some(now), 2, now, 30, 5),
        EscalationAction::Wait
    );
    assert_eq!(
        next_escalation_action(1, None, 2, now, 30, 5),
        EscalationAction::Wait
    );
}

#[test]
fn postpone_only_to_the_future() {
    let now = at(2026, 5, 1, 9, 0);
    assert!(validate_postpone_target(at(2026, 5, 2, 9, 0), now).is_ok());
    // в прошлое и на «сейчас» — нельзя: напоминание к такой дате уже не придёт.
    assert!(validate_postpone_target(at(2026, 4, 30, 9, 0), now).is_err());
    assert!(validate_postpone_target(now, now).is_err());
}

#[test]
fn taken_at_rejects_future_beyond_clock_skew() {
    let now = at(2026, 5, 1, 9, 0);
    assert!(validate_taken_at(at(2026, 4, 20, 9, 0), now).is_ok());
    // небольшой допуск на расхождение часов клиента и сервера.
    assert!(validate_taken_at(at(2026, 5, 1, 9, 5), now).is_ok());
    assert!(validate_taken_at(at(2026, 5, 1, 9, 6), now).is_err());
}

#[test]
fn postponed_due_moves_to_next_day_keeping_local_time() {
    // Астрахань UTC+4: приём в 09:00 местного = 05:00 UTC.
    let due = at(2026, 5, 1, 5, 0);
    // напоминание пришло до приёма — «на завтра» = следующий день, то же время.
    assert_eq!(
        postponed_due(astrakhan(), due, at(2026, 5, 1, 4, 30), 1),
        at(2026, 5, 2, 5, 0)
    );
    // приём ещё через пару дней — сдвигаем от его собственной даты.
    assert_eq!(
        postponed_due(astrakhan(), due, at(2026, 4, 28, 12, 0), 1),
        at(2026, 5, 2, 5, 0)
    );
    // просрочен на 3 дня — «на завтра» считается от сегодняшнего дня.
    assert_eq!(
        postponed_due(astrakhan(), due, at(2026, 5, 4, 10, 0), 1),
        at(2026, 5, 5, 5, 0)
    );
}

#[test]
fn postponed_due_keeps_local_time_across_dst() {
    // 28.03 09:00 CET (08:00 UTC) -> 29.03 09:00 CEST (07:00 UTC), а не +24 часа.
    assert_eq!(
        postponed_due(berlin(), at(2026, 3, 28, 8, 0), at(2026, 3, 28, 7, 0), 1),
        at(2026, 3, 29, 7, 0)
    );
}

fn sample_detail(status: DoseStatus) -> DoseDetail {
    let now = at(2026, 5, 1, 5, 0);
    let dose = Dose {
        id: 42,
        treatment_id: Some(1),
        due_at: now,
        status,
        api_key: Some("secret-key-123456789".to_string()),
        reminded_at: None,
        escalation_level: 0,
        last_escalated_at: None,
        taken_at: if status == DoseStatus::Taken {
            Some(now)
        } else {
            None
        },
        confirmed_by_member_id: None,
        note: None,
        clinic: None,
        original_due_at: None,
        unscheduled: false,
        snapshot_at: None,
        sequence: 0,
        updated_at: now,
        created_at: now,
    };
    DoseDetail {
        dose,
        treatment_active: Some(true),
        name: "Test pill".to_string(),
        kind: Some(TreatmentKind::Pill),
        category: None,
        dose_label: None,
        instructions: None,
        cycle_days: Some(3),
        clinic: None,
        dog_name: Some("Корги".to_string()),
        dog_id: Some(1),
        household_id: Some(1),
    }
}
