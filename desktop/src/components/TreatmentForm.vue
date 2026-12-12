<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from "vue";
import type {
  CreateTreatment,
  Dog,
  PillCategory,
  Treatment,
  TreatmentKind,
  UpdateTreatment,
} from "../api/types";
import { PILL_CATEGORY_LABEL, TREATMENT_KIND_LABEL } from "../api/types";
import { AlertTriangle, Info, Pencil, Plus } from "@lucide/vue";
import { useSettingsStore } from "../stores/settings";
import { useToastStore } from "../stores/toast";
import {
  addDaysYmd,
  defaultResumeDate,
  formatDateOnly,
  formatDateTime,
  todayYmd,
} from "../util/format";
import ModalDialog from "./ModalDialog.vue";

const props = defineProps<{
  dogs: Dog[];
  treatment?: Treatment | null;
}>();
const emit = defineEmits<{ (e: "close"): void; (e: "saved"): void }>();

const settings = useSettingsStore();
const toast = useToastStore();

const isEdit = !!props.treatment;
const saving = ref(false);
const cycleTouched = ref(false);

const PILL_PRESETS = [
  { days: 28, label: "28 дн." },
  { days: 30, label: "30 дн." },
  { days: 35, label: "35 дн. · Симпарика" },
  { days: 84, label: "84 дн. · Бравекто" },
  { days: 90, label: "90 дн." },
];

const VACCINE_PRESETS = [
  { days: 90, label: "90 дн." },
  { days: 180, label: "180 дн." },
  { days: 365, label: "365 дн. · ежегодно" },
];

type CreateDateMode = "first" | "last_taken";

const initialToday = todayYmd(settings.appTimezone);

const form = reactive({
  dog_id: props.treatment?.dog_id ?? props.dogs[0]?.id ?? null,
  name: props.treatment?.name ?? "",
  kind: (props.treatment?.kind ?? "pill") as TreatmentKind,
  category: (props.treatment?.category ?? "worm") as PillCategory,
  dose_label: props.treatment?.dose_label ?? "",
  cycle_days: props.treatment?.cycle_days ?? 90,
  reminder_time: props.treatment?.reminder_time?.slice(0, 5) ?? "09:00",
  // При создании: дата первого приёма (дефолт Сегодня) или дата последнего приёма.
  create_date_mode: "first" as CreateDateMode,
  start_date: isEdit ? "" : initialToday,
  last_taken_date: initialToday,
  // Опциональная дата авто-возобновления для выключенного лечения.
  resume_at: props.treatment?.resume_at ?? "",
  // При ручном включении прямо в форме редактирования.
  resume_from: props.treatment
    ? defaultResumeDate(props.treatment.reminder_time, settings.appTimezone)
    : initialToday,
  instructions: props.treatment?.instructions ?? "",
  clinic: props.treatment?.clinic ?? "",
  active: props.treatment?.active ?? true,
});

const cyclePresets = computed(() =>
  form.kind === "vaccine" ? VACCINE_PRESETS : PILL_PRESETS,
);

// При создании переключаем разумный дефолт цикла при смене вида (пока пользователь не правил цикл).
watch(
  () => form.kind,
  (kind) => {
    if (!isEdit && !cycleTouched.value) {
      form.cycle_days = kind === "vaccine" ? 365 : 90;
    }
  },
);

const computedNextFromLastTaken = computed(() => {
  if (!isValidYmd(form.last_taken_date)) return null;
  const days = Math.max(1, Math.trunc(Number(form.cycle_days) || 1));
  return addDaysYmd(form.last_taken_date, days);
});

const editContextNotice = computed<
  { tone: "warn" | "info"; text: string } | null
>(() => {
  if (!isEdit || !props.treatment) return null;
  const t = props.treatment;

  if (t.active && !form.active) {
    return {
      tone: "info",
      text: "Назначение встанет на паузу: будущие напоминания и события в календаре будут убраны, история принятых доз сохранится.",
    };
  }
  if (!t.active && form.active) {
    return {
      tone: "info",
      text: "Назначение возобновится с выбранной даты — прошлые «зимние» дозы создаваться не будут.",
    };
  }
  if (!form.active) return null;

  const cycleChanged = Number(form.cycle_days) !== t.cycle_days;
  const startShifted = form.start_date.trim() !== "";
  if (cycleChanged || startShifted) {
    return {
      tone: "warn",
      text: "Изменение цикла или даты начала перестроит всё незавершённое расписание (включая отложенные приёмы). История прошлых приёмов не изменится.",
    };
  }
  const timeChanged = form.reminder_time !== t.reminder_time.slice(0, 5);
  if (timeChanged) {
    return {
      tone: "info",
      text: "Изменено время приёма — будущие приёмы сдвинутся без дублей. История прошлых приёмов не изменится.",
    };
  }
  return null;
});

function isValidYmd(s: string): boolean {
  return /^\d{4}-\d{2}-\d{2}$/.test(s.trim());
}

function selectPreset(days: number) {
  cycleTouched.value = true;
  form.cycle_days = days;
}

onMounted(async () => {
  const tz = await settings.ensureAppTimezone();
  if (!isEdit && tz) {
    const serverToday = todayYmd(tz);
    if (form.start_date === initialToday) form.start_date = serverToday;
    if (form.last_taken_date === initialToday) form.last_taken_date = serverToday;
  }
});

async function submit() {
  const name = form.name.trim();
  if (!name) {
    toast.error("Введите название");
    return;
  }
  if (form.dog_id == null) {
    toast.error("Выберите собаку");
    return;
  }
  const cycleDays = Number(form.cycle_days);
  if (!Number.isInteger(cycleDays) || cycleDays < 1) {
    toast.error("Цикл должен быть целым числом не меньше 1 дня");
    return;
  }
  if (!/^\d{2}:\d{2}$/.test(form.reminder_time)) {
    toast.error("Укажите корректное время напоминания (ЧЧ:ММ)");
    return;
  }
  if (form.resume_at.trim() && !isValidYmd(form.resume_at)) {
    toast.error("Укажите корректную дату авто-включения");
    return;
  }

  saving.value = true;
  try {
    const api = settings.api();
    if (isEdit && props.treatment) {
      const t = props.treatment;
      const patch: UpdateTreatment = {};

      if (name !== t.name) patch.name = name;
      if (form.kind !== t.kind) patch.kind = form.kind;
      if (cycleDays !== t.cycle_days) patch.cycle_days = cycleDays;

      const timeStr = `${form.reminder_time}:00`;
      if (form.reminder_time !== t.reminder_time.slice(0, 5)) {
        patch.reminder_time = timeStr;
      }

      const nextDose = form.dose_label.trim() || null;
      if (nextDose !== (t.dose_label ?? null)) {
        patch.dose_label = nextDose;
      }

      const nextInstructions = form.instructions.trim() || null;
      if (nextInstructions !== (t.instructions ?? null)) {
        patch.instructions = nextInstructions;
      }

      const nextCategory = form.kind === "pill" ? form.category : null;
      if (nextCategory !== (t.category ?? null)) {
        patch.category = nextCategory;
      }

      const nextClinic =
        form.kind === "vaccine" ? form.clinic.trim() || null : null;
      if (nextClinic !== (t.clinic ?? null)) {
        patch.clinic = nextClinic;
      }

      if (form.active !== t.active) {
        patch.active = form.active;
      }

      if (!t.active && form.active) {
        if (form.resume_from.trim()) {
          if (!isValidYmd(form.resume_from)) {
            toast.error("Укажите корректную дату возобновления");
            saving.value = false;
            return;
          }
          patch.resume_from = form.resume_from.trim();
        }
      } else if (form.active && form.start_date.trim()) {
        if (!isValidYmd(form.start_date)) {
          toast.error("Укажите корректную дату следующего приёма");
          saving.value = false;
          return;
        }
        patch.start_date = form.start_date.trim();
      }

      if (!form.active) {
        const nextResumeAt = form.resume_at.trim() || null;
        if (nextResumeAt !== (t.resume_at ?? null) || (t.active && !form.active)) {
          patch.resume_at = nextResumeAt;
        }
      }

      if (Object.keys(patch).length === 0) {
        emit("close");
        return;
      }

      await api.updateTreatment(t.id, patch);
      toast.success("Назначение обновлено");
    } else {
      let startDate: string | null = null;
      if (form.active) {
        if (form.create_date_mode === "last_taken") {
          if (!isValidYmd(form.last_taken_date) || !computedNextFromLastTaken.value) {
            toast.error("Укажите дату последнего приёма");
            saving.value = false;
            return;
          }
          startDate = computedNextFromLastTaken.value;
        } else if (form.start_date.trim()) {
          if (!isValidYmd(form.start_date)) {
            toast.error("Укажите корректную дату первого приёма");
            saving.value = false;
            return;
          }
          startDate = form.start_date.trim();
        }
      }

      const payload: CreateTreatment = {
        dog_id: form.dog_id,
        name,
        kind: form.kind,
        category: form.kind === "pill" ? form.category : null,
        dose_label: form.dose_label.trim() || null,
        cycle_days: cycleDays,
        start_date: startDate,
        reminder_time: `${form.reminder_time}:00`,
        instructions: form.instructions.trim() || null,
        clinic: form.kind === "vaccine" ? form.clinic.trim() || null : null,
        active: form.active,
        resume_at: !form.active ? form.resume_at.trim() || null : null,
      };
      await api.createTreatment(payload);
      toast.success(
        form.active
          ? "Назначение добавлено"
          : "Сезонный шаблон добавлен (на паузе)",
      );
    }
    emit("saved");
  } catch (e) {
    toast.error(`Ошибка сохранения: ${(e as Error).message}`);
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <ModalDialog
    :title="isEdit ? 'Изменить назначение' : 'Новое назначение'"
    :icon="isEdit ? Pencil : Plus"
    @close="emit('close')"
  >
    <form id="treatment-form" class="form" @submit.prevent="submit">
      <div class="field">
        <label>Собака</label>
        <select v-model.number="form.dog_id" class="select" :disabled="isEdit">
          <option v-for="d in dogs" :key="d.id" :value="d.id">{{ d.name }}</option>
        </select>
      </div>

      <div class="field">
        <label>Название</label>
        <input
          v-model="form.name"
          class="input"
          placeholder="Напр. Симпарика или Нобивак DHPPi"
          required
        />
      </div>

      <div class="two">
        <div class="field">
          <label>Вид</label>
          <select v-model="form.kind" class="select">
            <option
              v-for="(label, value) in TREATMENT_KIND_LABEL"
              :key="value"
              :value="value"
            >
              {{ label }}
            </option>
          </select>
        </div>
        <div class="field">
          <label>Доза</label>
          <input
            v-model="form.dose_label"
            class="input"
            placeholder="1 таблетка"
          />
        </div>
      </div>

      <div v-if="form.kind === 'pill'" class="field">
        <label>Тип таблетки</label>
        <select v-model="form.category" class="select">
          <option
            v-for="(label, value) in PILL_CATEGORY_LABEL"
            :key="value"
            :value="value"
          >
            {{ label }}
          </option>
        </select>
        <span class="hint muted">
          Раздел в «Веткниге»: от клещей или от гельминтов.
        </span>
      </div>

      <div v-if="form.kind === 'vaccine'" class="field">
        <label>Ветклиника</label>
        <input
          v-model="form.clinic"
          class="input"
          placeholder="Напр. Беланта на Авиамоторной"
        />
        <span class="hint muted">
          Попадёт штампом в «Веткнигу» при отметке приёма.
        </span>
      </div>

      <div class="two">
        <div class="field">
          <label>Цикл, дней</label>
          <input
            v-model.number="form.cycle_days"
            class="input"
            type="number"
            min="1"
            step="1"
            required
            @input="cycleTouched = true"
          />
        </div>
        <div class="field">
          <label>Время напоминания</label>
          <input
            v-model="form.reminder_time"
            class="input"
            type="time"
            required
          />
        </div>
      </div>

      <div class="presets">
        <button
          v-for="p in cyclePresets"
          :key="p.days"
          type="button"
          class="preset"
          :class="{ on: Number(form.cycle_days) === p.days }"
          @click="selectPreset(p.days)"
        >
          {{ p.label }}
        </button>
      </div>

      <!-- Дата расписания: разный UX при создании vs редактировании -->
      <template v-if="!isEdit">
        <div v-if="form.active" class="field">
          <label>От какой даты считать расписание</label>
          <div class="mode-tabs">
            <button
              type="button"
              class="mode-btn"
              :class="{ on: form.create_date_mode === 'first' }"
              @click="form.create_date_mode = 'first'"
            >
              Первый приём
            </button>
            <button
              type="button"
              class="mode-btn"
              :class="{ on: form.create_date_mode === 'last_taken' }"
              @click="form.create_date_mode = 'last_taken'"
            >
              Последний приём был…
            </button>
          </div>

          <template v-if="form.create_date_mode === 'first'">
            <input v-model="form.start_date" class="input" type="date" />
            <span class="hint muted">
              По умолчанию — сегодня. Время берётся из «Время напоминания».
            </span>
          </template>
          <template v-else>
            <input v-model="form.last_taken_date" class="input" type="date" />
            <span v-if="computedNextFromLastTaken" class="hint accent">
              Следующий приём запланируется на
              <strong>{{ formatDateOnly(computedNextFromLastTaken) }}</strong>
              (через {{ form.cycle_days }} дн.).
            </span>
          </template>
        </div>

        <div v-else class="field">
          <label>
            Автоматически включить с даты
            <span class="optional">(необязательно)</span>
          </label>
          <input v-model="form.resume_at" class="input" type="date" />
          <span class="hint muted">
            Дата первого приёма не нужна для шаблона на паузе — её можно задать
            при включении.
          </span>
        </div>
      </template>

      <template v-else>
        <div v-if="!props.treatment?.active && form.active" class="field">
          <label>Дата первого приёма при возобновлении</label>
          <input v-model="form.resume_from" class="input" type="date" />
          <span class="hint muted">
            Прошлые пропущенные слоты за время паузы создаваться не будут.
          </span>
        </div>

        <div v-else-if="form.active" class="field">
          <label>
            Сдвинуть ближайший приём на
            <span class="optional">(необязательно)</span>
          </label>
          <input v-model="form.start_date" class="input" type="date" />
          <span class="hint muted">
            <template v-if="props.treatment?.next_due_at">
              Сейчас ближайший приём:
              {{ formatDateTime(props.treatment.next_due_at) }}. Оставьте
              пустым, чтобы сохранить текущую сетку.
            </template>
            <template v-else>
              Оставьте пустым — при смене цикла якорь пересчитается
              автоматически.
            </template>
          </span>
        </div>

        <div v-else class="field">
          <label>
            Автоматически включить с даты
            <span class="optional">(необязательно)</span>
          </label>
          <div class="row">
            <input v-model="form.resume_at" class="input" type="date" />
            <button
              v-if="form.resume_at"
              type="button"
              class="btn btn-ghost btn-sm"
              @click="form.resume_at = ''"
            >
              Очистить
            </button>
          </div>
          <span class="hint muted">
            В указанный день лечение включится само, а бот предупредит семью.
          </span>
        </div>
      </template>

      <div class="field">
        <label>Инструкция <span class="optional">(необязательно)</span></label>
        <textarea
          v-model="form.instructions"
          class="textarea"
          placeholder="Напр. Дать после еды"
        />
      </div>

      <label class="check">
        <input v-model="form.active" type="checkbox" />
        <span>Активно (генерировать дозы и напоминания)</span>
      </label>

      <div
        v-if="editContextNotice"
        class="notice"
        :class="editContextNotice.tone"
      >
        <AlertTriangle v-if="editContextNotice.tone === 'warn'" :size="16" />
        <Info v-else :size="16" />
        <span>{{ editContextNotice.text }}</span>
      </div>
    </form>

    <template #footer>
      <button type="button" class="btn btn-ghost" @click="emit('close')">
        Отмена
      </button>
      <button
        type="submit"
        form="treatment-form"
        class="btn btn-primary"
        :disabled="saving"
      >
        {{ saving ? "Сохраняю…" : isEdit ? "Сохранить" : "Добавить" }}
      </button>
    </template>
  </ModalDialog>
</template>

<style scoped>
.form {
  display: flex;
  flex-direction: column;
  gap: 0.85rem;
}
.two {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 0.85rem;
}
.presets {
  display: flex;
  flex-wrap: wrap;
  gap: 0.35rem;
  margin-top: -0.35rem;
}
.preset {
  border: 1.5px solid var(--corgi-wash);
  background: var(--surface);
  font-family: var(--font-display);
  font-weight: 500;
  font-size: 0.78rem;
  color: var(--ink-soft);
  padding: 0.22rem 0.65rem;
  border-radius: var(--r-pill);
  cursor: pointer;
  transition: all 0.14s ease;
}
.preset:hover {
  border-color: var(--corgi-soft);
  color: var(--ink);
}
.preset.on {
  background: linear-gradient(135deg, var(--corgi-deep), var(--corgi-btn));
  border-color: transparent;
  color: #fff;
}
.mode-tabs {
  display: inline-flex;
  background: var(--surface-2);
  border-radius: var(--r-pill);
  padding: 3px;
  gap: 0.2rem;
  align-self: flex-start;
  margin-bottom: 0.2rem;
}
.mode-btn {
  border: none;
  background: transparent;
  font-family: var(--font-display);
  font-size: 0.8rem;
  font-weight: 500;
  color: var(--ink-soft);
  padding: 0.28rem 0.75rem;
  border-radius: var(--r-pill);
  cursor: pointer;
  transition: all 0.14s ease;
}
.mode-btn.on {
  background: var(--surface);
  color: var(--ink);
  box-shadow: var(--shadow-sm);
}
.hint {
  font-size: 0.78rem;
}
.hint.accent {
  color: var(--corgi-deep);
}
.optional {
  font-weight: 400;
  color: var(--ink-faint);
}
.check {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  font-size: 0.9rem;
  color: var(--ink);
  cursor: pointer;
}
.check input {
  width: 18px;
  height: 18px;
  accent-color: var(--corgi-deep);
}
.notice {
  display: flex;
  align-items: flex-start;
  gap: 0.5rem;
  padding: 0.65rem 0.8rem;
  border-radius: var(--r-md);
  font-size: 0.82rem;
  line-height: 1.4;
}
.notice.warn {
  background: var(--warn-bg);
  color: #6b4b0e;
}
.notice.info {
  background: var(--calm-bg);
  color: #4f4059;
}
</style>
