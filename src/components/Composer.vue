<script setup lang="ts">
import { ArrowUp, Square } from "@lucide/vue";
import { computed, nextTick, onMounted, ref, useTemplateRef, watch } from "vue";
import { drafts } from "@/backend";
import { Button } from "./ui/button";

const props = defineProps<{
  draft: string;
  placeholder: string;
  busy?: boolean;
  large?: boolean;
  /** Sends the text. The draft is kept if it throws. */
  submit: (text: string) => Promise<unknown>;
}>();
defineEmits<{ stop: [] }>();

const area = useTemplateRef("area");
const text = computed({ get: () => drafts[props.draft] ?? "", set: (v) => (drafts[props.draft] = v) });
const error = ref("");
const sending = ref(false);

async function go() {
  if (sending.value || props.busy || !text.value.trim()) return;
  const draft = props.draft;
  sending.value = true;
  error.value = "";
  try {
    await props.submit(text.value);
    drafts[draft] = "";
  } catch (e) {
    error.value = String(e);
  } finally {
    sending.value = false;
  }
}
function enter(e: KeyboardEvent) {
  if (e.shiftKey || e.isComposing || e.keyCode === 229) return; // 229: WebKit's Enter that confirms an input method
  e.preventDefault();
  go();
}
function fit() {
  const el = area.value;
  if (!el) return;
  el.style.height = "auto";
  el.style.height = `${el.scrollHeight}px`;
}
watch(text, () => nextTick(fit));
watch(() => props.draft, () => { error.value = ""; area.value?.focus(); });
onMounted(() => { fit(); area.value?.focus(); });
</script>

<template>
  <form class="mx-auto w-full rounded-lg border border-input bg-popover focus-within:border-faint" @submit.prevent="go">
    <textarea
      ref="area"
      v-model="text"
      rows="1"
      aria-label="Message"
      :placeholder="placeholder"
      :readonly="sending"
      class="scroll block max-h-50 w-full resize-none px-4 pt-3 pb-1 leading-normal placeholder:text-faint"
      :class="large ? 'min-h-22 text-base' : 'min-h-10 text-sm'"
      @keydown.enter="enter"
    />
    <p v-if="error" role="alert" class="px-4 py-1 text-xs text-destructive select-text">{{ error }}</p>
    <div class="flex min-w-0 items-center gap-1 px-2 pt-1 pb-2">
      <slot />
      <span class="flex-1" />
      <Button v-if="busy" type="button" size="icon" aria-label="Stop" title="Stop" @click="$emit('stop')">
        <Square class="size-3 fill-current" />
      </Button>
      <Button v-else type="submit" size="icon" aria-label="Send" :disabled="sending || !text.trim()"><ArrowUp /></Button>
    </div>
    <slot name="panel" />
  </form>
</template>
