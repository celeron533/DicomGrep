<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";

const props = defineProps<{ entries: string[]; label: string }>();
const emit = defineEmits<{ select: [index: number] }>();
const trigger = ref<HTMLButtonElement | null>(null);
const popup = ref<HTMLElement | null>(null);
const open = ref(false);
const activeIndex = ref(0);
const position = ref({ left: 0, top: 0, minWidth: 0, maxHeight: 240 });

async function positionPopup() {
  if (!open.value || !trigger.value || !popup.value) return;
  const bounds = trigger.value.getBoundingClientRect();
  const margin = 8;
  const above = Math.max(0, bounds.top - margin);
  const below = Math.max(0, window.innerHeight - bounds.bottom - margin);
  const estimatedHeight = Math.min(240, popup.value.scrollHeight);
  const placeAbove = below < estimatedHeight && above > below;
  position.value = {
    left: Math.max(margin, bounds.left),
    top: bounds.bottom,
    minWidth: Math.min(bounds.width, window.innerWidth - 2 * margin),
    maxHeight: Math.min(240, placeAbove ? above : below),
  };
  await nextTick();
  if (!open.value || !popup.value) return;
  const size = popup.value.getBoundingClientRect();
  position.value.left = Math.max(margin, Math.min(bounds.left, window.innerWidth - size.width - margin));
  position.value.top = placeAbove ? bounds.top - size.height : bounds.bottom;
}

async function openPopup(index: number) {
  if (!props.entries.length) return;
  activeIndex.value = index;
  open.value = true;
  await nextTick();
  await positionPopup();
  scrollToActive();
}

function closePopup() {
  open.value = false;
}

function scrollToActive() {
  popup.value?.querySelector<HTMLElement>(`[data-index="${activeIndex.value}"]`)
    ?.scrollIntoView({ block: "nearest", inline: "nearest" });
}

function choose(index: number) {
  emit("select", index);
  closePopup();
  trigger.value?.focus();
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === "Tab") { closePopup(); return; }
  if (event.key === "Escape" && open.value) {
    closePopup();
    event.preventDefault();
    return;
  }
  if (!open.value) {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      void openPopup(event.key === "ArrowUp" ? props.entries.length - 1 : 0);
    }
    return;
  }
  switch (event.key) {
    case "ArrowDown": activeIndex.value = Math.min(activeIndex.value + 1, props.entries.length - 1); break;
    case "ArrowUp": activeIndex.value = Math.max(activeIndex.value - 1, 0); break;
    case "Home": activeIndex.value = 0; break;
    case "End": activeIndex.value = props.entries.length - 1; break;
    case "Enter":
    case " ": choose(activeIndex.value); event.preventDefault(); return;
    default: return;
  }
  event.preventDefault();
  scrollToActive();
}

function onPointerDown(event: PointerEvent) {
  const target = event.target;
  if (target instanceof Node && !trigger.value?.contains(target) && !popup.value?.contains(target)) closePopup();
}

function onScroll(event: Event) {
  if (event.target !== popup.value) void positionPopup();
}

const observer = new ResizeObserver(() => void positionPopup());
onMounted(() => {
  if (trigger.value) observer.observe(trigger.value);
  document.addEventListener("pointerdown", onPointerDown, true);
  window.addEventListener("resize", positionPopup);
  window.addEventListener("scroll", onScroll, true);
});
onBeforeUnmount(() => {
  observer.disconnect();
  document.removeEventListener("pointerdown", onPointerDown, true);
  window.removeEventListener("resize", positionPopup);
  window.removeEventListener("scroll", onScroll, true);
});
watch(() => props.entries, entries => {
  if (!entries.length) closePopup();
  else if (open.value) {
    activeIndex.value = Math.min(activeIndex.value, entries.length - 1);
    void nextTick(positionPopup);
  }
});
</script>

<template>
  <button ref="trigger" class="history" type="button" role="combobox" :aria-label="label"
          aria-haspopup="listbox" aria-controls="recent-search-options" :aria-expanded="open"
          :aria-activedescendant="open ? `recent-search-option-${activeIndex}` : undefined"
          :disabled="!entries.length" @click="open ? closePopup() : openPopup(0)" @keydown="onKeydown">
    <span>{{ label }}</span><span aria-hidden="true">▾</span>
  </button>
  <Teleport to="body">
    <div v-if="open" id="recent-search-options" ref="popup" class="history-popup" role="listbox"
         :aria-label="label"
         :style="{ left: `${position.left}px`, top: `${position.top}px`, minWidth: `${position.minWidth}px`, maxHeight: `${position.maxHeight}px` }">
      <div v-for="(entry, index) in entries" :id="`recent-search-option-${index}`" :key="index"
           class="history-option" :class="{ active: activeIndex === index }" role="option"
           :aria-selected="activeIndex === index" :data-index="index" :title="entry"
           @mouseenter="activeIndex = index" @mousedown.prevent @click="choose(index)">{{ entry }}</div>
    </div>
  </Teleport>
</template>
