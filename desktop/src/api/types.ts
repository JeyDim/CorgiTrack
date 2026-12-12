// Типы зеркалят serde-сериализацию бэкенда (server/src/models.rs).
// Перечисления сериализуются в lowercase; даты — RFC3339-строки.

export type TreatmentKind = "pill" | "vaccine";

/** Категория таблетки (для kind = "pill"): от клещей / от гельминтов. */
export type PillCategory = "tick" | "worm";

export type DoseStatus =
  | "planned"
  | "reminded"
  | "taken"
  | "missed"
  | "skipped";

export interface Household {
  id: number;
  name: string;
  calendar_token: string;
  created_at: string;
}

export interface Dog {
  id: number;
  household_id: number;
  name: string;
  created_at: string;
}

/** Создание собаки. household_id обязателен. */
export interface CreateDog {
  household_id: number;
  name: string;
}

/** Частичное обновление собаки: переданы только изменяемые поля. */
export interface UpdateDog {
  name?: string;
}

export interface FamilyMember {
  id: number;
  household_id: number;
  display_name: string;
  telegram_user_id: number | null;
  notify: boolean;
  /** Порядок обзвона при эскалации: 0 уведомляется первым, затем 1, 2, ... */
  escalation_order: number;
  created_at: string;
}

/** Создание члена семьи. household_id обязателен; остальное опционально. */
export interface CreateMember {
  household_id: number;
  display_name: string;
  telegram_user_id?: number | null;
  notify?: boolean;
  escalation_order?: number;
}

/** Частичное обновление члена семьи: переданы только изменяемые поля. */
export interface UpdateMember {
  display_name?: string;
  telegram_user_id?: number | null;
  notify?: boolean;
  escalation_order?: number;
}

export interface AppSettings {
  /** Пауза после первого напоминания до повторного вопроса тому же человеку (минуты). */
  escalation_first_delay_minutes: number;
  /** Пауза между последующими шагами эскалации — повтор/следующий по списку (минуты). */
  escalation_step_minutes: number;
  /** За сколько до приёма слать первое напоминание (минуты). */
  reminder_lookahead_minutes: number;
  /** Период фонового шедулера напоминаний (секунды). */
  scheduler_tick_seconds: number;
  updated_at: string;
  /** Часовой пояс сервера (`APP_TIMEZONE`), в котором считается расписание. */
  app_timezone: string;
}

/** Частичное обновление настроек: переданы только изменяемые поля. */
export type UpdateAppSettings = Partial<
  Omit<AppSettings, "updated_at" | "app_timezone">
>;

export interface Treatment {
  id: number;
  dog_id: number;
  name: string;
  kind: TreatmentKind;
  /** Категория таблетки (для kind = "pill"). NULL у прививок и старых записей. */
  category: PillCategory | null;
  dose_label: string | null;
  cycle_days: number;
  start_at: string;
  /** Формат HH:MM:SS. */
  reminder_time: string;
  instructions: string | null;
  active: boolean;
  /** Текущая ветклиника назначения (для прививок). */
  clinic: string | null;
  /** Момент постановки на паузу (null для активных). */
  paused_at: string | null;
  /** Опциональная локальная дата авто-возобновления (YYYY-MM-DD). */
  resume_at: string | null;
  updated_at: string;
  created_at: string;
  /** Ближайшая запланированная или напомненная доза (RFC3339), если есть. */
  next_due_at: string | null;
}

/** Плоское представление дозы для UI (без секретного api_key). Поля назначения —
 * это снимок дозы либо живое назначение, поэтому история приёма остаётся полной
 * даже после удаления назначения (тогда treatment_id = null). */
export interface DoseView {
  id: number;
  /** null, если назначение удалено (запись приёма при этом сохраняется). */
  treatment_id: number | null;
  treatment_name: string;
  /** Вид (снимок): нужен Веткниге, чтобы разнести приёмы по разделам. */
  kind: TreatmentKind | null;
  /** Категория таблетки (снимок): tick / worm. null у прививок и старых записей. */
  category: PillCategory | null;
  dog_name: string;
  dog_id: number | null;
  dose_label: string | null;
  instructions: string | null;
  due_at: string;
  status: DoseStatus;
  reminded_at: string | null;
  taken_at: string | null;
  note: string | null;
  /** Ветклиника записи: снимок дозы, для старых записей — клиника лечения. */
  clinic: string | null;
  /** Исходная плановая дата, если приём отложили (иначе null). */
  original_due_at: string | null;
  /** Приём добавлен вручную вне расписания. */
  unscheduled: boolean;
}

/** Сырой ряд дозы, который возвращает POST /doses/{id}/status. */
export interface Dose {
  id: number;
  /** null, если назначение удалено. */
  treatment_id: number | null;
  due_at: string;
  status: DoseStatus;
  reminded_at: string | null;
  taken_at: string | null;
  confirmed_by_member_id: number | null;
  note: string | null;
  original_due_at: string | null;
  unscheduled: boolean;
  created_at: string;
}

// ---- payloads ----

export interface CreateTreatment {
  dog_id: number;
  name: string;
  kind: TreatmentKind;
  category?: PillCategory | null;
  dose_label?: string | null;
  cycle_days: number;
  /** Календарная дата старта в APP_TIMEZONE (YYYY-MM-DD). Необязательна при выключенном шаблоне. */
  start_date?: string | null;
  /** Обратная совместимость: RFC3339-метка старта. */
  start_at?: string | null;
  reminder_time?: string | null;
  instructions?: string | null;
  active?: boolean | null;
  clinic?: string | null;
  /** Опциональная дата авто-возобновления (YYYY-MM-DD) при создании на паузе. */
  resume_at?: string | null;
}

export interface UpdateTreatment {
  name?: string;
  kind?: TreatmentKind;
  category?: PillCategory | null;
  dose_label?: string | null;
  cycle_days?: number;
  start_date?: string | null;
  start_at?: string | null;
  reminder_time?: string;
  instructions?: string | null;
  active?: boolean;
  clinic?: string | null;
  /** Дата авто-возобновления при паузе (null — очистить). */
  resume_at?: string | null;
  /** Дата первого приёма при ручном возобновлении (YYYY-MM-DD). */
  resume_from?: string | null;
}

export interface TreatmentFilter {
  dog_id?: number;
  household_id?: number;
}

export interface StatusUpdate {
  status: DoseStatus;
  note?: string | null;
  member_id?: number | null;
  /** Фактический момент приёма для status = "taken" (задним числом); по умолчанию — сейчас. */
  taken_at?: string | null;
}

/** Принятый приём вне расписания (задним числом). */
export interface CreateDose {
  treatment_id: number;
  /** Фактический момент приёма; не в будущем. */
  taken_at: string;
  note?: string | null;
  member_id?: number | null;
}

/** Отложить приём: новая плановая дата (в будущем). */
export interface PostponeDose {
  due_at: string;
  note?: string | null;
}

export interface DoseFilter {
  household_id?: number;
  treatment_id?: number;
  from?: string;
  to?: string;
  status?: DoseStatus;
  active_only?: boolean;
}

// ---- человекочитаемые метки (для UI) ----

export const DOSE_STATUS_LABEL: Record<DoseStatus, string> = {
  planned: "Запланировано",
  reminded: "Напоминание отправлено",
  taken: "Принято",
  missed: "Пропущено",
  skipped: "Пропущено вручную",
};

export const TREATMENT_KIND_LABEL: Record<TreatmentKind, string> = {
  pill: "Таблетка",
  vaccine: "Прививка",
};

export const PILL_CATEGORY_LABEL: Record<PillCategory, string> = {
  tick: "От клещей",
  worm: "От гельминтов",
};
