<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { useRouter } from "vue-router";
import {
  Bone,
  Building2,
  CalendarCheck,
  CalendarClock,
  CalendarPlus,
  Clock,
  Dog as DogIcon,
  PauseCircle,
  PawPrint,
  Pencil,
  Pill,
  PlayCircle,
  Plus,
  Syringe,
  Trash2,
} from "@lucide/vue";

import type { Dog, Treatment } from "../api/types";
import { PILL_CATEGORY_LABEL, TREATMENT_KIND_LABEL } from "../api/types";
import { useSettingsStore } from "../stores/settings";
import { useToastStore } from "../stores/toast";
import {
  addDaysYmd,
  defaultResumeDate,
  formatDate,
  formatDateOnly,
  formatDateShort,
  formatTime,
  todayYmd,
} from "../util/format";
import TreatmentForm from "../components/TreatmentForm.vue";
import ModalDialog from "../components/ModalDialog.vue";
import AddDoseForm from "../components/AddDoseForm.vue";

const router = useRouter();
const settings = useSettingsStore();
const toast = useToastStore();

const loading = ref(false);
const dogs = ref<Dog[]>([]);
const treatments = ref<Treatment[]>([]);

const showForm = ref(false);
const editing = ref<Treatment | null>(null);
const deleteTarget = ref<Treatment | null>(null);
const addDoseFor = ref<Treatment | null>(null);
const busyId = ref<number | null>(null);

// Модалка сезонной паузы (с опциональной датой авто-возобновления).
const pauseTarget = ref<Treatment | null>(null);
const pauseResumeAt = ref("");

// Модалка ручного возобновления (с выбором даты первого приёма).
const resumeTarget = ref<Treatment | null>(null);
const resumeFromDate = ref("");

const hasHousehold = computed(() => settings.householdId != null);

interface DogGroup {
  dog: Dog;
  active: Treatment[];
  paused: Treatment[];
  total: number;
}

const grouped = computed<DogGroup[]>(() => {
  const byDog = new Map<number, Treatment[]>();
  for (const t of treatments.value) {
    if (!byDog.has(t.dog_id)) byDog.set(t.dog_id, []);
    byDog.get(t.dog_id)!.push(t);
  }
  return dogs.value.map((dog) => {
    const items = byDog.get(dog.id) ?? [];
    const active = items.filter((t) => t.active);
    const paused = items.filter((t) => !t.active);
    return { dog, active, paused, total: items.length };
  });
});

async function reload() {
  if (settings.householdId == null) return;
  loading.value = true;
  try {
    const api = settings.api();
    const [dogList, treatmentList] = await Promise.all([
      api.listDogs(settings.householdId),
      api.listTreatments({ household_id: settings.householdId }),
    ]);
    dogs.value = dogList;
    treatments.value = treatmentList;
  } catch (e) {
    toast.error(`Не удалось загрузить: ${(e as Error).message}`);
  } finally {
    loading.value = false;
  }
}

function openCreate() {
  if (!dogs.value.length) {
    toast.error("Сначала добавьте собаку в разделе «Собаки»");
    return;
  }
  editing.value = null;
  showForm.value = true;
}

function openEdit(t: Treatment) {
  editing.value = t;
  showForm.value = true;
}

function onSaved() {
  showForm.value = false;
  editing.value = null;
  reload();
}

function requestToggle(t: Treatment) {
  if (t.active) {
    pauseTarget.value = t;
    pauseResumeAt.value = "";
  } else {
    resumeTarget.value = t;
    resumeFromDate.value = defaultResumeDate(
      t.reminder_time,
      settings.appTimezone,
    );
  }
}

async function confirmPause() {
  const target = pauseTarget.value;
  if (!target) return;
  const resumeAt = pauseResumeAt.value.trim() || null;
  if (resumeAt && !/^\d{4}-\d{2}-\d{2}$/.test(resumeAt)) {
    toast.error("Укажите корректную дату авто-включения");
    return;
  }
  busyId.value = target.id;
  try {
    await settings.api().updateTreatment(target.id, {
      active: false,
      resume_at: resumeAt,
    });
    toast.success(
      resumeAt
        ? `Лечение на паузе до ${formatDateOnly(resumeAt)} — будущие напоминания и события в календаре убраны`
        : "Лечение на паузе — будущие напоминания и события в календаре убраны",
    );
    pauseTarget.value = null;
    await reload();
  } catch (e) {
    toast.error(`Ошибка: ${(e as Error).message}`);
  } finally {
    busyId.value = null;
  }
}

function setResumeQuick(offsetDays: number) {
  const base = todayYmd(settings.appTimezone);
  resumeFromDate.value = offsetDays === 0 ? base : addDaysYmd(base, offsetDays);
}

async function confirmResume() {
  const target = resumeTarget.value;
  if (!target) return;
  const date = resumeFromDate.value.trim();
  if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) {
    toast.error("Укажите дату первого приёма");
    return;
  }
  busyId.value = target.id;
  try {
    await settings.api().updateTreatment(target.id, {
      active: true,
      resume_from: date,
    });
    toast.success(`Лечение возобновлено с ${formatDateOnly(date)}`);
    resumeTarget.value = null;
    await reload();
  } catch (e) {
    toast.error(`Ошибка: ${(e as Error).message}`);
  } finally {
    busyId.value = null;
  }
}

async function confirmDelete() {
  if (!deleteTarget.value) return;
  const target = deleteTarget.value;
  busyId.value = target.id;
  try {
    await settings.api().deleteTreatment(target.id);
    toast.success("Назначение удалено");
    deleteTarget.value = null;
    await reload();
  } catch (e) {
    toast.error(`Ошибка удаления: ${(e as Error).message}`);
  } finally {
    busyId.value = null;
  }
}

onMounted(() => {
  settings.ensureAppTimezone();
  reload();
});
watch(() => settings.householdId, reload);
</script>

<template>
  <div class="view">
    <header class="view-head spread">
      <div>
        <h1><Pill :size="24" /> Лечения</h1>
        <p class="muted">Таблетки и прививки — расписание приёмов.</p>
      </div>
      <button
        v-if="hasHousehold && dogs.length"
        type="button"
        class="btn btn-primary"
        @click="openCreate"
      >
        <Plus :size="18" /> Добавить
      </button>
    </header>

    <div v-if="!hasHousehold" class="empty card">
      <div class="empty-emoji"><DogIcon :size="52" /></div>
      <h3>Семья не выбрана</h3>
      <p class="muted">
        Выберите семью в настройках, чтобы управлять лечениями.
      </p>
      <button
        type="button"
        class="btn btn-primary"
        @click="router.push({ name: 'settings' })"
      >
        Перейти в настройки
      </button>
    </div>

    <div v-else-if="loading" class="loading">
      <span class="paw-loader">
        <span><PawPrint :size="22" /></span>
        <span><PawPrint :size="22" /></span>
        <span><PawPrint :size="22" /></span>
      </span>
    </div>

    <div v-else-if="!dogs.length" class="empty card">
      <div class="empty-emoji"><Bone :size="52" /></div>
      <h3>Нет собак</h3>
      <p class="muted">
        Добавьте собаку в разделе «Собаки» — и здесь появятся назначения.
      </p>
      <button
        type="button"
        class="btn btn-primary"
        @click="router.push({ name: 'dogs' })"
      >
        Перейти к собакам
      </button>
    </div>

    <div v-else class="dogs">
      <section v-for="g in grouped" :key="g.dog.id" class="dog-block">
        <div class="dog-head">
          <span class="dog-emoji"><DogIcon :size="20" /></span>
          <h2>{{ g.dog.name }}</h2>
          <span class="count muted">{{ g.total }}</span>
        </div>

        <div v-if="!g.total" class="card empty-row muted">
          Пока нет назначений
        </div>

        <template v-else>
          <!-- Активные назначения -->
          <div v-if="g.active.length" class="t-list">
            <article v-for="t in g.active" :key="t.id" class="t-row card">
              <div class="t-kind" :title="TREATMENT_KIND_LABEL[t.kind]">
                <component
                  :is="t.kind === 'vaccine' ? Syringe : Pill"
                  :size="24"
                />
              </div>

              <div class="t-main">
                <div class="t-title-line">
                  <strong>{{ t.name }}</strong>
                  <span v-if="t.next_due_at" class="next-pill">
                    <CalendarClock :size="13" />
                    {{ formatDateShort(t.next_due_at) }},
                    {{ formatTime(t.next_due_at) }}
                  </span>
                </div>
                <div class="t-meta muted small">
                  <span v-if="t.kind === 'pill' && t.category" class="cat-tag">
                    {{ PILL_CATEGORY_LABEL[t.category] }}
                  </span>
                  <span v-if="t.dose_label">{{ t.dose_label }}</span>
                  <span>· каждые {{ t.cycle_days }} дн.</span>
                  <span class="t-inline">
                    · <Clock :size="13" /> {{ t.reminder_time.slice(0, 5) }}
                  </span>
                  <span v-if="t.clinic" class="t-inline">
                    · <Building2 :size="13" /> {{ t.clinic }}
                  </span>
                </div>
                <p
                  v-if="t.instructions"
                  class="t-instr muted small"
                  :title="t.instructions"
                >
                  {{ t.instructions }}
                </p>
              </div>

              <button
                type="button"
                role="switch"
                :aria-checked="t.active"
                :aria-label="`Поставить «${t.name}» на паузу`"
                class="toggle on"
                :disabled="busyId === t.id"
                title="Поставить на паузу"
                @click="requestToggle(t)"
              >
                <span class="knob" />
              </button>

              <div class="t-actions">
                <button
                  type="button"
                  class="btn btn-ghost btn-sm"
                  title="Добавить пропущенный приём"
                  :aria-label="`Добавить приём для «${t.name}»`"
                  @click="addDoseFor = t"
                >
                  <CalendarPlus :size="16" />
                </button>
                <button
                  type="button"
                  class="btn btn-ghost btn-sm"
                  title="Изменить"
                  :aria-label="`Изменить «${t.name}»`"
                  @click="openEdit(t)"
                >
                  <Pencil :size="16" />
                </button>
                <button
                  type="button"
                  class="btn btn-ghost btn-sm"
                  title="Удалить"
                  :aria-label="`Удалить «${t.name}»`"
                  @click="deleteTarget = t"
                >
                  <Trash2 :size="16" />
                </button>
              </div>
            </article>
          </div>

          <!-- Сезонные / на паузе -->
          <div v-if="g.paused.length" class="paused-section">
            <div class="paused-head muted small">
              <PauseCircle :size="14" />
              <span>На паузе ({{ g.paused.length }})</span>
            </div>
            <div class="t-list">
              <article
                v-for="t in g.paused"
                :key="t.id"
                class="t-row card inactive"
              >
                <div class="t-kind" :title="TREATMENT_KIND_LABEL[t.kind]">
                  <component
                    :is="t.kind === 'vaccine' ? Syringe : Pill"
                    :size="24"
                  />
                </div>

                <div class="t-main">
                  <div class="t-title-line">
                    <strong>{{ t.name }}</strong>
                    <span class="badge calm">
                      На паузе<template v-if="t.paused_at">
                        с {{ formatDateShort(t.paused_at) }}</template
                      >
                    </span>
                    <span v-if="t.resume_at" class="resume-tag">
                      <CalendarCheck :size="13" />
                      включится {{ formatDateOnly(t.resume_at) }}
                    </span>
                  </div>
                  <div class="t-meta muted small">
                    <span
                      v-if="t.kind === 'pill' && t.category"
                      class="cat-tag"
                    >
                      {{ PILL_CATEGORY_LABEL[t.category] }}
                    </span>
                    <span v-if="t.dose_label">{{ t.dose_label }}</span>
                    <span>· каждые {{ t.cycle_days }} дн.</span>
                    <span class="t-inline">
                      · <Clock :size="13" /> {{ t.reminder_time.slice(0, 5) }}
                    </span>
                    <span v-if="t.clinic" class="t-inline">
                      · <Building2 :size="13" /> {{ t.clinic }}
                    </span>
                  </div>
                  <p
                    v-if="t.instructions"
                    class="t-instr muted small"
                    :title="t.instructions"
                  >
                    {{ t.instructions }}
                  </p>
                </div>

                <button
                  type="button"
                  role="switch"
                  :aria-checked="t.active"
                  :aria-label="`Возобновить «${t.name}»`"
                  class="toggle"
                  :disabled="busyId === t.id"
                  title="Возобновить"
                  @click="requestToggle(t)"
                >
                  <span class="knob" />
                </button>

                <div class="t-actions">
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    title="Добавить пропущенный приём"
                    :aria-label="`Добавить приём для «${t.name}»`"
                    @click="addDoseFor = t"
                  >
                    <CalendarPlus :size="16" />
                  </button>
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    title="Изменить"
                    :aria-label="`Изменить «${t.name}»`"
                    @click="openEdit(t)"
                  >
                    <Pencil :size="16" />
                  </button>
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    title="Удалить"
                    :aria-label="`Удалить «${t.name}»`"
                    @click="deleteTarget = t"
                  >
                    <Trash2 :size="16" />
                  </button>
                </div>
              </article>
            </div>
          </div>
        </template>
      </section>
    </div>

    <!-- форма создания/редактирования -->
    <TreatmentForm
      v-if="showForm"
      :dogs="dogs"
      :treatment="editing"
      @close="showForm = false"
      @saved="onSaved"
    />

    <!-- постановка на паузу с опциональным авто-возобновлением -->
    <ModalDialog
      v-if="pauseTarget"
      title="Поставить на паузу?"
      :icon="PauseCircle"
      @close="pauseTarget = null"
    >
      <form id="pause-form" class="dialog-form" @submit.prevent="confirmPause">
        <p class="dialog-text">
          Назначение <strong>«{{ pauseTarget.name }}»</strong> будет поставлено
          на паузу: будущие напоминания и события в календаре уберутся. История
          уже принятых приёмов останется в Веткниге.
        </p>

        <div class="field">
          <label>
            Автоматически включить с даты
            <span class="optional">(необязательно)</span>
          </label>
          <input v-model="pauseResumeAt" class="input" type="date" />
          <span class="hint muted">
            Оставьте пустым для ручного включения, или укажите дату (например,
            1 апреля) — лечение включится само, а бот предупредит семью.
          </span>
        </div>
      </form>
      <template #footer>
        <button type="button" class="btn btn-ghost" @click="pauseTarget = null">
          Отмена
        </button>
        <button
          type="submit"
          form="pause-form"
          class="btn btn-primary"
          :disabled="busyId === pauseTarget.id"
        >
          Поставить на паузу
        </button>
      </template>
    </ModalDialog>

    <!-- ручное возобновление с выбором даты первого приёма -->
    <ModalDialog
      v-if="resumeTarget"
      title="Возобновить лечение"
      :icon="PlayCircle"
      @close="resumeTarget = null"
    >
      <form id="resume-form" class="dialog-form" @submit.prevent="confirmResume">
        <p class="dialog-text">
          Возобновляем <strong>«{{ resumeTarget.name }}»</strong> (цикл
          {{ resumeTarget.cycle_days }} дн., напоминание в
          {{ resumeTarget.reminder_time.slice(0, 5) }}). Прошлые «зимние»
          пропуски создаваться не будут.
        </p>

        <div class="field">
          <label>Дата первого приёма</label>
          <div class="quick-row">
            <button
              type="button"
              class="preset"
              :class="{ on: resumeFromDate === todayYmd(settings.appTimezone) }"
              @click="setResumeQuick(0)"
            >
              Сегодня
            </button>
            <button
              type="button"
              class="preset"
              :class="{
                on:
                  resumeFromDate ===
                  addDaysYmd(todayYmd(settings.appTimezone), 1),
              }"
              @click="setResumeQuick(1)"
            >
              Завтра
            </button>
          </div>
          <input v-model="resumeFromDate" class="input" type="date" required />
          <span v-if="resumeTarget.paused_at" class="hint muted">
            Было на паузе с {{ formatDate(resumeTarget.paused_at) }}.
          </span>
        </div>
      </form>
      <template #footer>
        <button
          type="button"
          class="btn btn-ghost"
          @click="resumeTarget = null"
        >
          Отмена
        </button>
        <button
          type="submit"
          form="resume-form"
          class="btn btn-primary"
          :disabled="busyId === resumeTarget.id"
        >
          Возобновить
        </button>
      </template>
    </ModalDialog>

    <!-- подтверждение удаления -->
    <ModalDialog
      v-if="deleteTarget"
      title="Удалить назначение?"
      @close="deleteTarget = null"
    >
      <p>
        Назначение <strong>«{{ deleteTarget.name }}»</strong> будет удалено, а
        будущие напоминания прекратятся. История уже принятых доз сохранится в
        Веткниге. Действие необратимо.
      </p>
      <template #footer>
        <button
          type="button"
          class="btn btn-ghost"
          @click="deleteTarget = null"
        >
          Отмена
        </button>
        <button
          type="button"
          class="btn btn-danger-soft"
          :disabled="busyId === deleteTarget.id"
          @click="confirmDelete"
        >
          Удалить
        </button>
      </template>
    </ModalDialog>

    <AddDoseForm
      v-if="addDoseFor"
      :treatment-id="addDoseFor.id"
      @close="addDoseFor = null"
      @saved="
        addDoseFor = null;
        reload();
      "
    />
  </div>
</template>

<style scoped>
.view {
  display: flex;
  flex-direction: column;
  gap: 1.4rem;
}
.view-head h1 {
  font-size: 1.8rem;
  display: inline-flex;
  align-items: center;
  gap: 0.55rem;
}
.view-head p {
  margin: 0.3rem 0 0;
}

.loading {
  display: flex;
  justify-content: center;
  padding: 3rem;
}
.empty {
  text-align: center;
  padding: 2.6rem 2rem;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.6rem;
}
.empty-emoji {
  color: var(--corgi);
  line-height: 0;
}

.dogs {
  display: flex;
  flex-direction: column;
  gap: 1.5rem;
}
.dog-head {
  display: flex;
  align-items: center;
  gap: 0.6rem;
  margin-bottom: 0.7rem;
}
.dog-head h2 {
  font-size: 1.15rem;
}
.dog-emoji {
  display: inline-flex;
  align-items: center;
  color: var(--corgi-deep);
}
.count {
  font-size: 0.85rem;
  background: var(--corgi-wash);
  padding: 0.05rem 0.55rem;
  border-radius: var(--r-pill);
}
.empty-row {
  padding: 0.9rem 1.1rem;
  font-size: 0.9rem;
}

.t-list {
  display: flex;
  flex-direction: column;
  gap: 0.6rem;
}
.paused-section {
  margin-top: 0.9rem;
  display: flex;
  flex-direction: column;
  gap: 0.45rem;
}
.paused-head {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
  font-family: var(--font-display);
  font-weight: 500;
  padding-left: 0.2rem;
}
.t-row {
  display: flex;
  align-items: center;
  gap: 0.9rem;
  padding: 0.8rem 1rem;
  transition:
    transform 0.14s ease,
    box-shadow 0.14s ease;
}
.t-row:hover {
  transform: translateY(-1px);
  box-shadow: var(--shadow-md);
}
.t-row.inactive {
  background: var(--surface-2);
  opacity: 0.82;
}
.t-kind {
  width: 2rem;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--corgi-deep);
}
.t-main {
  flex: 1;
  min-width: 0;
}
.t-title-line {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 0.45rem;
}
.t-main strong {
  font-size: 1rem;
}
.next-pill {
  display: inline-flex;
  align-items: center;
  gap: 0.25rem;
  font-size: 0.76rem;
  font-weight: 600;
  color: var(--corgi-deep);
  background: var(--corgi-wash);
  padding: 0.1rem 0.55rem;
  border-radius: var(--r-pill);
}
.resume-tag {
  display: inline-flex;
  align-items: center;
  gap: 0.25rem;
  font-size: 0.76rem;
  font-weight: 600;
  color: #3f6b3b;
  background: var(--ok-bg);
  padding: 0.1rem 0.55rem;
  border-radius: var(--r-pill);
}
.t-meta {
  display: flex;
  gap: 0.35rem;
  flex-wrap: wrap;
  align-items: center;
  margin-top: 0.25rem;
}
.t-instr {
  margin: 0.25rem 0 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.small {
  font-size: 0.82rem;
}
.cat-tag {
  background: var(--corgi-wash);
  color: var(--ink);
  padding: 0.02rem 0.5rem;
  border-radius: var(--r-pill);
  font-weight: 600;
}
.t-inline {
  display: inline-flex;
  align-items: center;
  gap: 0.2rem;
}
.t-actions {
  display: flex;
  gap: 0.2rem;
}

/* переключатель активности */
.toggle {
  width: 44px;
  height: 26px;
  border-radius: var(--r-pill);
  border: none;
  background: var(--paper-deep);
  position: relative;
  cursor: pointer;
  transition: background 0.18s ease;
  flex: none;
}
.toggle.on {
  background: linear-gradient(135deg, var(--corgi-deep), var(--corgi-btn));
}
.toggle .knob {
  position: absolute;
  top: 3px;
  left: 3px;
  width: 20px;
  height: 20px;
  border-radius: 50%;
  background: #fff;
  box-shadow: var(--shadow-sm);
  transition: transform 0.18s cubic-bezier(0.2, 0.8, 0.3, 1.2);
}
.toggle.on .knob {
  transform: translateX(18px);
}
.toggle:disabled {
  opacity: 0.6;
  cursor: not-allowed;
}

/* модалки паузы/возобновления */
.dialog-form {
  display: flex;
  flex-direction: column;
  gap: 0.85rem;
}
.dialog-text {
  margin: 0;
  line-height: 1.45;
}
.quick-row {
  display: flex;
  gap: 0.4rem;
  margin-bottom: 0.2rem;
}
.preset {
  border: 1.5px solid var(--corgi-wash);
  background: var(--surface);
  font-family: var(--font-display);
  font-weight: 500;
  font-size: 0.82rem;
  color: var(--ink-soft);
  padding: 0.25rem 0.75rem;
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
.optional {
  font-weight: 400;
  color: var(--ink-faint);
}
.hint {
  font-size: 0.78rem;
}
</style>
