use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};

/// Трёхзначное поле для PATCH-запросов: отличает «поле не передано» от «явно передан null».
/// Используется с `#[serde(default)]`, чтобы nullable-колонки можно было реально очищать.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PatchField<T> {
    #[default]
    Missing,
    Null,
    Value(T),
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for PatchField<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Option::<T>::deserialize(deserializer)? {
            Some(v) => Ok(Self::Value(v)),
            None => Ok(Self::Null),
        }
    }
}

impl<T> PatchField<T> {
    pub fn is_present(&self) -> bool {
        !matches!(self, Self::Missing)
    }

    pub fn apply_to(self, current: Option<T>) -> Option<T> {
        match self {
            Self::Missing => current,
            Self::Null => None,
            Self::Value(v) => Some(v),
        }
    }
}

impl PatchField<String> {
    /// Применить патч строкового поля: пустые и пробельные строки трактуем как очистку в None.
    pub fn apply_trimmed(self, current: Option<String>) -> Option<String> {
        match self {
            Self::Missing => current,
            Self::Null => None,
            Self::Value(v) => {
                let trimmed = v.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "treatmentkind", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum TreatmentKind {
    Pill,
    Vaccine,
}

/// Категория таблетки (для kind = Pill): от клещей / от гельминтов.
/// Для прививок и старых записей категория отсутствует (NULL).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "pillcategory", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum PillCategory {
    Tick,
    Worm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "dosestatus", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum DoseStatus {
    Planned,
    Reminded,
    Taken,
    Missed,
    Skipped,
}

impl DoseStatus {
    /// Человекочитаемая метка статуса (для iCal/UI).
    pub fn label(self) -> &'static str {
        match self {
            DoseStatus::Planned => "запланировано",
            DoseStatus::Reminded => "напоминание отправлено",
            DoseStatus::Taken => "принято",
            DoseStatus::Missed => "пропущено",
            DoseStatus::Skipped => "пропущено вручную",
        }
    }
}

/// Глобальные операционные настройки (одна строка в таблице app_settings).
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AppSettings {
    /// Пауза после первого напоминания до повторного вопроса тому же человеку (минуты).
    pub escalation_first_delay_minutes: i32,
    /// Пауза между последующими шагами эскалации — повтор/следующий по списку (минуты).
    pub escalation_step_minutes: i32,
    /// За сколько до приёма рассылать первое напоминание (минуты).
    pub reminder_lookahead_minutes: i32,
    /// Период фонового шедулера напоминаний (секунды).
    pub scheduler_tick_seconds: i32,
    pub updated_at: DateTime<Utc>,
}

/// Ответ GET/PATCH /api/v1/settings: включает `app_timezone` сервера для синхронизации UI.
#[derive(Debug, Clone, Serialize)]
pub struct AppSettingsView {
    #[serde(flatten)]
    pub settings: AppSettings,
    pub app_timezone: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Household {
    pub id: i32,
    pub name: String,
    pub calendar_token: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct FamilyMember {
    pub id: i32,
    pub household_id: i32,
    pub display_name: String,
    pub telegram_user_id: Option<i64>,
    pub notify: bool,
    /// Порядок обзвона при эскалации: 0 уведомляется первым, затем 1, 2, ...
    pub escalation_order: i32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Dog {
    pub id: i32,
    pub household_id: i32,
    pub name: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Treatment {
    pub id: i32,
    pub dog_id: i32,
    pub name: String,
    pub kind: TreatmentKind,
    /// Категория таблетки (для kind = Pill): от клещей / от гельминтов. NULL у прививок.
    pub category: Option<PillCategory>,
    pub dose_label: Option<String>,
    pub cycle_days: i32,
    pub start_at: DateTime<Utc>,
    pub reminder_time: NaiveTime,
    pub instructions: Option<String>,
    pub active: bool,
    /// Текущая ветклиника назначения (для прививок); снимок попадает в дозу при приёме.
    pub clinic: Option<String>,
    /// Момент постановки назначения на паузу (NULL для активных).
    pub paused_at: Option<DateTime<Utc>>,
    /// Опциональная локальная дата авто-возобновления сезонного назначения.
    pub resume_at: Option<NaiveDate>,
    pub updated_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// Представление назначения для API с ближайшей запланированной/напомненной дозой.
#[derive(Debug, Clone, Serialize)]
pub struct TreatmentView {
    #[serde(flatten)]
    pub treatment: Treatment,
    pub next_due_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Dose {
    pub id: i32,
    /// NULL, если исходное назначение удалено (история приёма при этом сохраняется
    /// благодаря снимку настроек в самой дозе — см. колонки-снимки в схеме).
    pub treatment_id: Option<i32>,
    pub due_at: DateTime<Utc>,
    pub status: DoseStatus,
    pub api_key: Option<String>,
    pub reminded_at: Option<DateTime<Utc>>,
    /// Текущий шаг эскалации: 0 — не уведомляли, 1 — отправлено первое напоминание, далее +1 за шаг.
    pub escalation_level: i32,
    /// Момент последнего шага эскалации (от него отсчитываются интервалы ожидания).
    pub last_escalated_at: Option<DateTime<Utc>>,
    pub taken_at: Option<DateTime<Utc>>,
    pub confirmed_by_member_id: Option<i32>,
    pub note: Option<String>,
    /// Ветклиника на момент приёма — снимок из treatments.clinic при отметке «принято».
    pub clinic: Option<String>,
    /// Исходный слот расписания, если приём отложили (NULL — не переносили).
    pub original_due_at: Option<DateTime<Utc>>,
    /// Приём добавлен вручную вне расписания.
    pub unscheduled: bool,
    /// Момент фиксации снимка назначения (NULL — доза ещё читает живое назначение).
    pub snapshot_at: Option<DateTime<Utc>>,
    /// Ревизия события (SEQUENCE для iCal).
    pub sequence: i32,
    pub updated_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// Доза с уже разрешёнными данными назначения и собаки — то, что нужно для
/// напоминаний, календаря и отчётов. Каждое поле — это «снимок дозы (если
/// snapshot_at IS NOT NULL), иначе живое назначение» (см. `DETAIL_SELECT`).
/// Поэтому деталь читается даже когда назначение удалено (`dose.treatment_id` = NULL),
/// а заполнение ранее пустых полей в treatments не меняет старые принятые дозы.
#[derive(Debug, Clone)]
pub struct DoseDetail {
    pub dose: Dose,
    /// Флаг активности живого назначения (None, если назначение удалено).
    pub treatment_active: Option<bool>,
    pub name: String,
    pub kind: Option<TreatmentKind>,
    pub category: Option<PillCategory>,
    pub dose_label: Option<String>,
    pub instructions: Option<String>,
    pub cycle_days: Option<i32>,
    pub clinic: Option<String>,
    pub dog_name: Option<String>,
    pub dog_id: Option<i32>,
    pub household_id: Option<i32>,
}

/// Плоское представление дозы для JSON-ответов API (без секретного api_key).
/// Все поля назначения — разрешённые (снимок дозы либо живое назначение), чтобы
/// история приёма оставалась полной после удаления назначения.
#[derive(Debug, Clone, Serialize)]
pub struct DoseView {
    pub id: i32,
    /// NULL, если назначение удалено (запись приёма при этом сохраняется).
    pub treatment_id: Option<i32>,
    pub treatment_name: String,
    pub kind: Option<TreatmentKind>,
    pub category: Option<PillCategory>,
    pub dog_name: String,
    pub dog_id: Option<i32>,
    pub dose_label: Option<String>,
    pub instructions: Option<String>,
    pub due_at: DateTime<Utc>,
    pub status: DoseStatus,
    pub reminded_at: Option<DateTime<Utc>>,
    pub taken_at: Option<DateTime<Utc>>,
    pub note: Option<String>,
    /// Ветклиника записи: снимок дозы, для старых записей — откат к клинике лечения.
    pub clinic: Option<String>,
    /// Исходная плановая дата, если приём отложили.
    pub original_due_at: Option<DateTime<Utc>>,
    /// Приём добавлен вручную вне расписания.
    pub unscheduled: bool,
}

impl DoseView {
    pub fn from_detail(d: &DoseDetail) -> Self {
        Self {
            id: d.dose.id,
            treatment_id: d.dose.treatment_id,
            treatment_name: d.name.clone(),
            kind: d.kind,
            category: d.category,
            dog_name: d.dog_name.clone().unwrap_or_default(),
            dog_id: d.dog_id,
            dose_label: d.dose_label.clone(),
            instructions: d.instructions.clone(),
            due_at: d.dose.due_at,
            status: d.dose.status,
            reminded_at: d.dose.reminded_at,
            taken_at: d.dose.taken_at,
            note: d.dose.note.clone(),
            clinic: d.clinic.clone(),
            original_due_at: d.dose.original_due_at,
            unscheduled: d.dose.unscheduled,
        }
    }
}
