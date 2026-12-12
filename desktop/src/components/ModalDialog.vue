<script setup lang="ts">
import { nextTick, onMounted, onUnmounted, ref, type Component } from "vue";
import { X } from "@lucide/vue";

defineProps<{ title?: string; icon?: Component }>();
const emit = defineEmits<{ (e: "close"): void }>();

const dialogRef = ref<HTMLElement | null>(null);
let previouslyFocused: HTMLElement | null = null;

const FOCUSABLE =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

function onKey(e: KeyboardEvent) {
  if (e.key === "Escape") {
    emit("close");
    return;
  }
  if (e.key !== "Tab" || !dialogRef.value) return;

  const focusables = Array.from(
    dialogRef.value.querySelectorAll<HTMLElement>(FOCUSABLE),
  ).filter((el) => el.offsetParent !== null);
  if (!focusables.length) return;

  const first = focusables[0];
  const last = focusables[focusables.length - 1];
  const active = document.activeElement as HTMLElement | null;

  if (e.shiftKey) {
    if (!active || active === first || !dialogRef.value.contains(active)) {
      e.preventDefault();
      last.focus();
    }
  } else if (!active || active === last || !dialogRef.value.contains(active)) {
    e.preventDefault();
    first.focus();
  }
}

onMounted(async () => {
  previouslyFocused = document.activeElement as HTMLElement | null;
  window.addEventListener("keydown", onKey);
  await nextTick();
  if (dialogRef.value) {
    const firstInput = dialogRef.value.querySelector<HTMLElement>(
      "input:not([disabled]), select:not([disabled]), textarea:not([disabled])",
    );
    (firstInput ?? dialogRef.value).focus();
  }
});

onUnmounted(() => {
  window.removeEventListener("keydown", onKey);
  previouslyFocused?.focus();
});
</script>

<template>
  <Teleport to="body">
    <div class="modal-backdrop" @click.self="emit('close')">
      <div
        ref="dialogRef"
        class="modal card"
        role="dialog"
        aria-modal="true"
        :aria-label="title ?? 'Диалог'"
        tabindex="-1"
      >
        <div class="modal-head">
          <h3>
            <component :is="icon" v-if="icon" :size="19" />
            {{ title }}
          </h3>
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            aria-label="Закрыть"
            title="Закрыть"
            @click="emit('close')"
          >
            <X :size="16" />
          </button>
        </div>
        <div class="modal-body">
          <slot />
        </div>
        <div v-if="$slots.footer" class="modal-foot">
          <slot name="footer" />
        </div>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
.modal-backdrop {
  position: fixed;
  inset: 0;
  background: rgba(74, 52, 42, 0.4);
  backdrop-filter: blur(3px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 1.5rem;
  z-index: 900;
  animation: fade 0.18s ease;
}
.modal {
  width: 100%;
  max-width: 520px;
  max-height: 90vh;
  overflow: auto;
  box-shadow: var(--shadow-lg);
  animation: pop 0.22s cubic-bezier(0.2, 0.8, 0.3, 1.15);
}
.modal:focus {
  outline: none;
}
.modal-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 1.1rem 1.3rem 0.6rem;
}
.modal-head h3 {
  display: inline-flex;
  align-items: center;
  gap: 0.5rem;
}
.modal-body {
  padding: 0.4rem 1.3rem 1rem;
}
.modal-foot {
  padding: 0.6rem 1.3rem 1.2rem;
  display: flex;
  justify-content: flex-end;
  gap: 0.6rem;
}
@keyframes fade {
  from {
    opacity: 0;
  }
}
@keyframes pop {
  from {
    opacity: 0;
    transform: translateY(14px) scale(0.96);
  }
}
</style>
