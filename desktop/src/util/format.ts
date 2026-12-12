// Форматирование дат в локальной таймзоне пользователя и утилиты календарных дат.

const dateFmt = new Intl.DateTimeFormat("ru-RU", {
  day: "2-digit",
  month: "long",
  year: "numeric",
});
const dateShortFmt = new Intl.DateTimeFormat("ru-RU", {
  day: "2-digit",
  month: "short",
});
const timeFmt = new Intl.DateTimeFormat("ru-RU", {
  hour: "2-digit",
  minute: "2-digit",
});

export function formatDate(iso: string): string {
  return dateFmt.format(new Date(iso));
}

export function formatDateShort(iso: string): string {
  return dateShortFmt.format(new Date(iso));
}

export function formatTime(iso: string): string {
  return timeFmt.format(new Date(iso));
}

export function formatDateTime(iso: string): string {
  return `${formatDate(iso)}, ${formatTime(iso)}`;
}

/** Безопасное форматирование календарной даты YYYY-MM-DD без сдвига таймзон. */
export function formatDateOnly(ymd: string): string {
  const parsed = parseYmd(ymd);
  if (!parsed) return ymd;
  return dateFmt.format(new Date(parsed.y, parsed.m - 1, parsed.d));
}

/** Короткое форматирование календарной даты YYYY-MM-DD (напр. «01 апр.»). */
export function formatDateOnlyShort(ymd: string): string {
  const parsed = parseYmd(ymd);
  if (!parsed) return ymd;
  return dateShortFmt.format(new Date(parsed.y, parsed.m - 1, parsed.d));
}

function parseYmd(ymd: string): { y: number; m: number; d: number } | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(ymd.trim());
  if (!m) return null;
  return { y: Number(m[1]), m: Number(m[2]), d: Number(m[3]) };
}

/** Календарная дата (YYYY-MM-DD) сегодня в указанной таймзоне (или локальной). */
export function todayYmd(tz?: string | null): string {
  return toDateInput(new Date().toISOString(), tz);
}

/** ISO-метка → календарная дата YYYY-MM-DD в заданной таймзоне (или локальной). */
export function toDateInput(iso: string, tz?: string | null): string {
  const d = new Date(iso);
  if (tz) {
    try {
      return new Intl.DateTimeFormat("en-CA", {
        timeZone: tz,
        year: "numeric",
        month: "2-digit",
        day: "2-digit",
      }).format(d);
    } catch {
      // Фоллбэк на локальную зону при неизвестной IANA-зоне.
    }
  }
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** Прибавить `days` календарных дней к дате YYYY-MM-DD (без влияния DST/TZ). */
export function addDaysYmd(ymd: string, days: number): string {
  const parsed = parseYmd(ymd);
  if (!parsed) return ymd;
  const dt = new Date(Date.UTC(parsed.y, parsed.m - 1, parsed.d + days));
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${dt.getUTCFullYear()}-${pad(dt.getUTCMonth() + 1)}-${pad(dt.getUTCDate())}`;
}

/** Дефолтная дата возобновления: сегодня, если `reminderTime` (HH:MM) ещё не прошло в `tz`, иначе завтра. */
export function defaultResumeDate(
  reminderTime: string,
  tz?: string | null,
): string {
  const today = todayYmd(tz);
  const targetHm = reminderTime.slice(0, 5);
  let nowHm: string;
  try {
    nowHm = new Intl.DateTimeFormat("en-GB", {
      timeZone: tz || undefined,
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    }).format(new Date());
  } catch {
    const now = new Date();
    const pad = (n: number) => String(n).padStart(2, "0");
    nowHm = `${pad(now.getHours())}:${pad(now.getMinutes())}`;
  }
  return targetHm > nowHm ? today : addDaysYmd(today, 1);
}

/** Локальный ключ дня (YYYY-MM-DD) для группировки доз. */
export function dayKey(iso: string): string {
  const d = new Date(iso);
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

/** Человечный заголовок дня: Сегодня / Завтра / дата. */
export function humanDay(iso: string): string {
  const d = new Date(iso);
  const today = new Date();
  const diff = Math.round(
    (startOfDay(d).getTime() - startOfDay(today).getTime()) / 86_400_000,
  );
  if (diff === 0) return "Сегодня";
  if (diff === 1) return "Завтра";
  if (diff === -1) return "Вчера";
  return formatDate(iso);
}

function startOfDay(d: Date): Date {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate());
}

/** ISO → значение для <input type="datetime-local"> (локальное время). */
export function toDatetimeLocal(iso: string): string {
  const d = new Date(iso);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(
    d.getHours(),
  )}:${pad(d.getMinutes())}`;
}
