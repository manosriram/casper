<script setup lang="ts">
import { ArrowUp, Square } from "@lucide/vue";
import { computed, nextTick, onMounted, ref, useTemplateRef, watch } from "vue";
import { choicesFor, drafts, machines, providersFor, threads, type Choice, type MachineStatus, type Pick } from "@/backend";
import { find, is, mentions, tidy } from "@/mentions";
import MachineIcon from "./MachineIcon.vue";
import ProviderIcon from "./ProviderIcon.vue";
import { Button } from "./ui/button";

const props = defineProps<{
  draft: string;
  placeholder: string;
  busy?: boolean;
  large?: boolean;
  /** The model of this thread, or the one a new thread starts with. */
  own?: Pick;
  /** The machine this thread runs on (filters available models). */
  machineId?: number | null;
  /** Allow `@machine` in the popup to pick the target machine (New Thread). */
  pickMachine?: boolean;
  /** `@model` hands the message over right away. In a new thread, `own` goes first. */
  handsOver?: boolean;
  /** Sends the text to `own` if it `starts`, and to the models in `to` one after the other. The draft is kept if it throws. */
  submit: (text: string, to: Choice[], starts: boolean) => Promise<unknown>;
}>();
const emit = defineEmits<{ stop: []; "pick-machine": [id: number] }>();

const area = useTemplateRef("area");
const text = computed({ get: () => drafts[props.draft] ?? "", set: (v) => (drafts[props.draft] = v) });
const error = ref("");
const sending = ref(false);

// ---- @model & @machine ----
/** What's typed after `@` at the cursor, or `null`. */
const typed = ref<string | null>(null);
const active = ref(0);
const availChoices = computed(() => choicesFor(props.machineId));
const availProviders = computed(() => providersFor(props.machineId));
/** Models used lately come first. */
const sorted = computed(() => {
  const rank = (c: Choice) => threads.value.findIndex((t) => is(c, t)) + 1 || Infinity;
  return [...availChoices.value].sort((a, b) => (rank(a) === rank(b) ? 0 : rank(a) - rank(b)));
});
const provider = (c: Choice) => availProviders.value.find((p) => p.id === c.provider)?.name ?? "";
const hits = computed(() => {
  if (typed.value === null) return [];
  const q = tidy(typed.value);
  const meant = find(q);
  const fit = (c: Choice) => {
    if (c === meant) return 0;
    const names = [c.alias ?? "", c.handle, c.name, provider(c)].map(tidy);
    return names.some((n) => n.startsWith(q)) ? 1 : names.some((n) => n.includes(q)) ? 2 : 3;
  };
  return sorted.value.filter((c) => fit(c) < 3).sort((a, b) => fit(a) - fit(b)).slice(0, 7);
});
const machineHits = computed<MachineStatus[]>(() => {
  if (!props.pickMachine || typed.value === null || machines.value.length < 2) return [];
  const q = typed.value.toLowerCase();
  return machines.value.filter((m) => m.online && m.name.toLowerCase().includes(q)).slice(0, 5);
});
const totalHits = computed(() => hits.value.length + machineHits.value.length);
/** The name is typed in full, so Enter sends. */
const whole = computed(() => {
  const [first, q] = [hits.value[0], tidy(typed.value ?? "")];
  return !!first && (first.alias === q || tidy(first.handle) === q);
});
const named = computed(() => mentions(text.value));
const starts = computed(() => !props.handsOver || !named.value.length || is(named.value[0], props.own));
/** Who gets the message, after `own` if that starts. */
const to = computed(() => named.value.slice(named.value[0] && is(named.value[0], props.own) ? 1 : 0));
const route = computed(() => {
  const names = to.value.map((c) => c.name).join(", then ");
  if (!names) return "";
  if (starts.value) return `Then goes to ${names}`;
  return to.value.length > 1 ? `Goes to ${names}` : `Opens a linked thread with ${names}`;
});

function look() {
  const el = area.value;
  const m = el && el.selectionStart === el.selectionEnd && el.value.slice(0, el.selectionStart).match(/(?:^|[\s(])@([\w./:-]*)$/);
  typed.value = m ? m[1] : null;
  active.value = 0;
}
async function choose(c: Choice) {
  const el = area.value!;
  const end = el.selectionStart;
  const start = end - typed.value!.length - 1;
  const put = `@${c.handle} `;
  text.value = text.value.slice(0, start) + put + text.value.slice(end).replace(/^ /, "");
  typed.value = null;
  await nextTick();
  el.focus();
  el.setSelectionRange(start + put.length, start + put.length);
}
async function chooseMachine(m: MachineStatus) {
  const el = area.value!;
  const end = el.selectionStart;
  const start = end - typed.value!.length - 1;
  text.value = text.value.slice(0, start) + text.value.slice(end).replace(/^ /, "");
  typed.value = null;
  emit("pick-machine", m.id);
  await nextTick();
  el.focus();
  el.setSelectionRange(start, start);
}
function pickAt(idx: number) {
  if (idx < hits.value.length) choose(hits.value[idx]);
  else if (machineHits.value[idx - hits.value.length]) chooseMachine(machineHits.value[idx - hits.value.length]);
}

// ---- Sending ----
const canSend = computed(() => !sending.value && !!text.value.trim() && (!props.busy || !starts.value));

async function go() {
  if (!canSend.value) return;
  const draft = props.draft;
  sending.value = true;
  error.value = "";
  try {
    const rest = named.value.reduce((t, c) => t.replaceAll(`@${c.handle}`, ""), text.value);
    if (!rest.trim()) throw `Add what ${named.value[0].name} should do.`;
    await props.submit(text.value, to.value, starts.value);
    drafts[draft] = "";
  } catch (e) {
    error.value = String(e);
  } finally {
    sending.value = false;
  }
}
function key(e: KeyboardEvent) {
  if (e.isComposing || e.keyCode === 229) return; // 229: WebKit's Enter that confirms an input method
  const n = totalHits.value;
  if (n && !(e.key === "Enter" && whole.value && active.value === 0)) {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") active.value = (active.value + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
    else if (e.key === "Enter" || e.key === "Tab") pickAt(active.value);
    else if (e.key === "Escape") typed.value = null;
    else return;
    return e.preventDefault();
  }
  if (e.key !== "Enter" || e.shiftKey) return;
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
watch(() => props.draft, () => { error.value = ""; typed.value = null; area.value?.focus(); });
onMounted(() => { fit(); area.value?.focus(); });
</script>

<template>
  <form class="mx-auto flex w-full flex-col overflow-hidden rounded-lg bg-popover ring-1 ring-input focus-within:ring-faint" @submit.prevent="go">
    <div v-if="totalHits" id="models" role="listbox" :aria-label="machineHits.length ? 'Models and machines' : 'Models'" class="p-1" :class="large ? 'order-1 border-t' : 'border-b'">
      <div :class="machineHits.length && hits.length ? 'flex gap-1' : ''">
        <div v-if="hits.length" role="group" :aria-label="handsOver ? 'Hand over to' : 'Models'" class="min-w-0 flex-1">
          <div class="px-3 py-1 text-[11px] text-faint">{{ handsOver ? "Hand over to" : "Models" }}</div>
          <div
            v-for="(c, i) in hits"
            :id="`model-${i}`"
            :key="`${c.provider} ${c.model}`"
            role="option"
            :aria-selected="i === active"
            class="flex h-7 items-center gap-2 rounded-md px-3 aria-selected:bg-active"
            @mousemove="active = i"
            @mousedown.prevent="choose(c)"
          >
            <ProviderIcon :provider="c.provider" /><span class="min-w-0 truncate">@{{ c.handle }}</span>
            <span class="ml-auto shrink-0 text-xs text-muted-foreground">{{ provider(c) }}</span>
          </div>
        </div>
        <div v-if="machineHits.length" role="group" aria-label="Machines" class="min-w-0 flex-1">
          <div class="px-3 py-1 text-[11px] text-faint">Machines</div>
          <div
            v-for="(m, j) in machineHits"
            :id="`model-${hits.length + j}`"
            :key="m.id"
            role="option"
            :aria-selected="hits.length + j === active"
            class="flex h-7 items-center gap-2 rounded-md px-3 aria-selected:bg-active"
            @mousemove="active = hits.length + j"
            @mousedown.prevent="chooseMachine(m)"
          >
            <MachineIcon :icon="m.icon" /><span class="min-w-0 truncate">@{{ m.name }}</span>
            <span class="ml-auto shrink-0 text-xs text-muted-foreground tabular-nums">{{ m.active_agents }} active</span>
          </div>
        </div>
      </div>
    </div>
    <textarea
      ref="area"
      v-model="text"
      rows="1"
      aria-label="Message"
      aria-autocomplete="list"
      :aria-controls="hits.length ? 'models' : undefined"
      :aria-activedescendant="hits.length ? `model-${active}` : undefined"
      :placeholder="placeholder"
      :readonly="sending"
      class="scroll block max-h-50 w-full resize-none px-4 pb-1 leading-normal placeholder:text-faint"
      :class="large ? 'min-h-22 pt-4 text-base' : 'min-h-10 pt-3 text-sm'"
      @keydown="key"
      @input="look"
      @click="look"
      @blur="typed = null"
    />
    <p v-if="error" role="alert" class="px-4 py-1 text-xs text-destructive select-text">{{ error }}</p>
    <div class="flex min-w-0 items-center gap-1 px-2 pt-1 pb-2">
      <slot />
      <span class="mr-2 min-w-0 flex-1 truncate text-right text-xs text-muted-foreground" role="status" :title="route">{{ route }}</span>
      <Button v-if="busy" type="button" size="icon" :variant="starts ? 'default' : 'outline'" aria-label="Stop" title="Stop" @click="$emit('stop')">
        <Square class="size-3 fill-current" />
      </Button>
      <Button v-if="!busy || !starts" type="submit" size="icon" aria-label="Send" :disabled="!canSend"><ArrowUp /></Button>
    </div>
    <slot name="panel" />
  </form>
</template>
