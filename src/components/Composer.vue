<script setup lang="ts">
import { ArrowUp, Square } from "@lucide/vue";
import { computed, nextTick, onMounted, ref, useTemplateRef, watch } from "vue";
import { choicesFor, drafts, machines, providersFor, threads, type Choice, type MachineStatus, type Pick, type Provider } from "@/backend";
import { find, is, mentions, pieces, tidy } from "@/mentions";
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
  /** `@model` / `@machine` hands the message over right away. In a new thread, `own` goes first. */
  handsOver?: boolean;
  /** Sends the text to `own` if it `starts`, and to the models in `to` one after the other. The draft is kept if it throws. */
  submit: (text: string, to: Choice[], starts: boolean) => Promise<unknown>;
}>();
defineEmits<{ stop: [] }>();

const editor = useTemplateRef("editor");
const text = computed({ get: () => drafts[props.draft] ?? "", set: (v) => (drafts[props.draft] = v) });
const error = ref("");
const sending = ref(false);

// ---- Inline SVG markup for contenteditable mention pills (no `@` shown) ----
function providerSvg(p: Provider): string {
  if (p === "claude") {
    return `<svg viewBox="0 0 16 16" fill="none" stroke="var(--claude)" stroke-width="1.7" stroke-linecap="round" style="width:12px;height:12px;flex:none"><path d="M8 1.5v13M1.5 8h13M3.4 3.4l9.2 9.2M12.6 3.4l-9.2 9.2"/></svg>`;
  }
  if (p === "opencode") {
    return `<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="miter" style="width:12px;height:12px;flex:none"><path d="M3.5 2h9v12h-9z"/><path d="M6.5 8h3v3h-3z" fill="currentColor" stroke="none"/></svg>`;
  }
  return `<svg viewBox="0 0 16 16" fill="none" stroke="var(--live)" stroke-width="2.2" stroke-linecap="round" style="width:12px;height:12px;flex:none"><path d="M2 13.5C4.6 13.5 5.6 3 8 3s3.4 10.5 6 10.5"/></svg>`;
}

function machineSvg(icon: string): string {
  let body = `<rect x="2" y="3" width="12" height="8" rx="1.5"/><path d="M6 13.5h4"/>`;
  if (icon === "mac-mini") body = `<rect x="1.8" y="5" width="12.4" height="6.5" rx="2"/><path d="M4.7 8.25h.01M7 8.25h.01M11.3 8.25h.01"/>`;
  else if (icon === "macbook") body = `<rect x="3.3" y="3" width="9.4" height="7" rx="1.2"/><path d="M1.5 12.7h13"/>`;
  else if (icon === "server") body = `<rect x="2.5" y="2" width="11" height="4.6" rx="1.3"/><rect x="2.5" y="9.4" width="11" height="4.6" rx="1.3"/><path d="M5 4.3h.01M8.5 4.3H11M5 11.7h.01M8.5 11.7H11"/>`;
  else if (icon === "android") body = `<path d="M2 12a6 6 0 0 1 12 0zM4.5 7.1 3.2 4.8M11.5 7.1l1.3-2.3M5.8 9.8h.01M10.2 9.8h.01"/>`;
  return `<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" style="width:12px;height:12px;flex:none">${body}</svg>`;
}

function makePill(handle: string, label: string, svg: string): HTMLSpanElement {
  const span = document.createElement("span");
  span.contentEditable = "false";
  span.dataset.mention = handle;
  span.className =
    "mx-0.5 inline-flex select-none items-center gap-1 rounded-md bg-active px-1.5 py-0.5 align-baseline text-[0.92em] font-medium text-foreground ring-1 ring-border";
  span.innerHTML = `${svg}<span></span>`;
  span.querySelector("span")!.textContent = label;
  return span;
}

function serialize(root: HTMLElement): string {
  let out = "";
  const walk = (node: Node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      out += (node.textContent ?? "").replace(/\u00a0/g, " ");
    } else if (node instanceof HTMLElement) {
      if (node.dataset.mention) {
        out += `@${node.dataset.mention}`;
      } else if (node.tagName === "BR") {
        out += "\n";
      } else if (node.tagName === "DIV" || node.tagName === "P") {
        if (out && !out.endsWith("\n")) out += "\n";
        node.childNodes.forEach(walk);
      } else {
        node.childNodes.forEach(walk);
      }
    }
  };
  root.childNodes.forEach(walk);
  return out;
}

function renderDraft(val: string) {
  const el = editor.value;
  if (!el) return;
  if (serialize(el) === val) return;
  el.innerHTML = "";
  for (const p of pieces(val)) {
    if (p.model) el.appendChild(makePill(p.text, p.text, providerSvg(p.model.provider)));
    else if (p.machine) el.appendChild(makePill(p.machine.name, p.machine.name, machineSvg(p.machine.icon)));
    else if (p.text) el.appendChild(document.createTextNode(p.text));
  }
}

// ---- @model & @machine ----
const typed = ref<string | null>(null);
const active = ref(0);
const availChoices = computed(() => choicesFor(props.machineId));
const availProviders = computed(() => providersFor(props.machineId));
const sorted = computed(() => {
  const rank = (c: Choice) => threads.value.findIndex((t) => is(c, t)) + 1 || Infinity;
  return [...availChoices.value].sort((a, b) => (rank(a) === rank(b) ? 0 : rank(a) - rank(b)));
});
const provider = (c: Choice) => availProviders.value.find((p) => p.id === c.provider)?.name ?? "";
const hits = computed(() => {
  if (typed.value === null) return [];
  const q = tidy(typed.value);
  const meant = find(q, props.machineId);
  const fit = (c: Choice) => {
    if (c === meant) return 0;
    const names = [c.alias ?? "", c.handle, c.name, provider(c)].map(tidy);
    return names.some((n) => n.startsWith(q)) ? 1 : names.some((n) => n.includes(q)) ? 2 : 3;
  };
  return sorted.value.filter((c) => fit(c) < 3).sort((a, b) => fit(a) - fit(b)).slice(0, 7);
});
const machineHits = computed<MachineStatus[]>(() => {
  if (typed.value === null || !machines.value.length) return [];
  const q = typed.value.toLowerCase();
  return machines.value.filter((m) => m.online && m.name.toLowerCase().includes(q)).slice(0, 5);
});
const totalHits = computed(() => hits.value.length + machineHits.value.length);
const whole = computed(() => {
  const [first, q] = [hits.value[0], tidy(typed.value ?? "")];
  return !!first && (first.alias === q || tidy(first.handle) === q);
});

const named = computed(() => mentions(text.value, props.own, props.machineId));
const sameHost = (c: Choice) => !c.machine_id || c.machine_id === props.machineId;
const starts = computed(() => !props.handsOver || !named.value.length || (is(named.value[0], props.own) && sameHost(named.value[0])));
const to = computed(() => named.value.slice(named.value[0] && is(named.value[0], props.own) && sameHost(named.value[0]) ? 1 : 0));
const route = computed(() => {
  const label = (c: Choice) => (c.machine_name ? `${c.name} on ${c.machine_name}` : c.name);
  const names = to.value.map(label).join(", then ");
  if (!names) return "";
  if (starts.value) return `Then goes to ${names}`;
  return to.value.length > 1 ? `Goes to ${names}` : `Opens a linked thread with ${names}`;
});

function caretMention(): { node: Text; start: number; end: number; query: string } | null {
  const sel = window.getSelection();
  if (!sel || !sel.isCollapsed || !sel.rangeCount) return null;
  const { startContainer, startOffset } = sel.getRangeAt(0);
  if (startContainer.nodeType !== Node.TEXT_NODE) return null;
  const before = (startContainer.textContent ?? "").slice(0, startOffset);
  const m = before.match(/(?:^|[\s(])@([\w./:-]*)$/);
  if (!m) return null;
  return { node: startContainer as Text, start: startOffset - m[1].length - 1, end: startOffset, query: m[1] };
}

function look() {
  const el = editor.value;
  if (el) text.value = serialize(el);
  const m = caretMention();
  const next = m ? m.query : null;
  if (next !== typed.value) active.value = 0;
  typed.value = next;
}

function removeAdjacentPill(): boolean {
  const el = editor.value;
  const sel = window.getSelection();
  if (!el || !sel || !sel.isCollapsed || !sel.rangeCount) return false;
  const { startContainer, startOffset } = sel.getRangeAt(0);

  const isPill = (n: Node | null): n is HTMLElement =>
    n instanceof HTMLElement && typeof n.dataset.mention === "string";
  const isSingleSpace = (n: Node | null): n is Text =>
    n !== null && n.nodeType === Node.TEXT_NODE && /^[\s\u00a0]$/.test((n as Text).data);

  // Case 1: caret directly inside editor
  if (startContainer === el && startOffset > 0) {
    const prev = el.childNodes[startOffset - 1];
    if (isPill(prev)) {
      prev.remove();
      text.value = serialize(el);
      return true;
    }
    if (isSingleSpace(prev) && isPill(prev.previousSibling)) {
      prev.previousSibling.remove();
      prev.remove();
      text.value = serialize(el);
      return true;
    }
    return false;
  }

  // Case 2: caret in a text node at offset 0 (right after pill) or offset 1 (right after the trailing space)
  if (startContainer.nodeType === Node.TEXT_NODE) {
    const t = startContainer as Text;
    const prev = t.previousSibling;
    if (startOffset === 0 && isPill(prev)) {
      prev.remove();
      text.value = serialize(el);
      return true;
    }
    if (startOffset === 1 && /^[\s\u00a0]$/.test(t.data[0] ?? "") && isPill(prev)) {
      t.deleteData(0, 1);
      prev.remove();
      const range = document.createRange();
      range.setStart(t, 0);
      range.collapse(true);
      sel.removeAllRanges();
      sel.addRange(range);
      text.value = serialize(el);
      return true;
    }
  }
  return false;
}

function insertPill(handle: string, label: string, svg: string) {
  const el = editor.value;
  if (!el) return;
  const m = caretMention();
  const sel = window.getSelection();
  if (m && sel) {
    const range = document.createRange();
    range.setStart(m.node, m.start);
    range.setEnd(m.node, m.end);
    range.deleteContents();
    const pill = makePill(handle, label, svg);
    const space = document.createTextNode("\u00a0");
    range.insertNode(space);
    range.insertNode(pill);
    range.setStart(space, 1);
    range.collapse(true);
    sel.removeAllRanges();
    sel.addRange(range);
  }
  typed.value = null;
  text.value = serialize(el);
  el.focus();
}

function choose(c: Choice) {
  insertPill(c.handle, c.handle, providerSvg(c.provider));
}

function chooseMachine(m: MachineStatus) {
  insertPill(m.name, m.name, machineSvg(m.icon));
}

function pickAt(idx: number) {
  if (idx < hits.value.length) choose(hits.value[idx]);
  else if (machineHits.value[idx - hits.value.length]) chooseMachine(machineHits.value[idx - hits.value.length]);
}

function onPaste(e: ClipboardEvent) {
  e.preventDefault();
  const plain = e.clipboardData?.getData("text/plain") ?? "";
  document.execCommand("insertText", false, plain);
  look();
}

// ---- Sending ----
const canSend = computed(() => !sending.value && !!text.value.trim() && (!props.busy || !starts.value));

async function go() {
  if (!canSend.value) return;
  const draft = props.draft;
  sending.value = true;
  error.value = "";
  try {
    let rest = text.value;
    for (const c of named.value) {
      rest = rest.replaceAll(`@${c.handle}`, "");
      if (c.machine_name) rest = rest.replaceAll(`@${c.machine_name}`, "");
    }
    if (!rest.trim()) throw `Add what ${named.value[0].name} should do.`;
    await props.submit(text.value, to.value, starts.value);
    drafts[draft] = "";
    if (editor.value) editor.value.innerHTML = "";
  } catch (e) {
    error.value = String(e);
  } finally {
    sending.value = false;
  }
}

function key(e: KeyboardEvent) {
  if (e.isComposing || e.keyCode === 229) return;
  const n = totalHits.value;
  if (n && !(e.key === "Enter" && whole.value && active.value === 0)) {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      active.value = (active.value + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
      nextTick(() => document.getElementById(`model-${active.value}`)?.scrollIntoView({ block: "nearest" }));
    } else if (e.key === "Enter" || e.key === "Tab") pickAt(active.value);
    else if (e.key === "Escape") typed.value = null;
    else return;
    return e.preventDefault();
  }
  if (e.key === "Backspace" && !e.metaKey && !e.ctrlKey && !e.altKey) {
    if (removeAdjacentPill()) {
      e.preventDefault();
      return;
    }
  }
  if (e.key !== "Enter" || e.shiftKey) return;
  e.preventDefault();
  go();
}
function onKeyUp(e: KeyboardEvent) {
  if (["ArrowDown", "ArrowUp", "Enter", "Tab", "Escape"].includes(e.key)) return;
  look();
}

watch(
  () => props.draft,
  async () => {
    error.value = "";
    typed.value = null;
    await nextTick();
    renderDraft(text.value);
    editor.value?.focus();
  },
);
onMounted(() => {
  renderDraft(text.value);
  editor.value?.focus();
});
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
            <ProviderIcon :provider="c.provider" /><span class="min-w-0 truncate">{{ c.handle }}</span>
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
            <MachineIcon :icon="m.icon" /><span class="min-w-0 truncate">{{ m.name }}</span>
            <span class="ml-auto shrink-0 text-xs text-muted-foreground tabular-nums">{{ m.active_agents }} active</span>
          </div>
        </div>
      </div>
    </div>
    <div class="relative">
      <div
        v-if="!text"
        class="pointer-events-none absolute inset-x-4 text-faint select-none"
        :class="large ? 'top-4 text-base' : 'top-3 text-sm'"
      >
        {{ placeholder }}
      </div>
      <div
        ref="editor"
        :contenteditable="!sending"
        role="textbox"
        aria-multiline="true"
        aria-label="Message"
        aria-autocomplete="list"
        :aria-controls="totalHits ? 'models' : undefined"
        :aria-activedescendant="totalHits ? `model-${active}` : undefined"
        class="scroll block max-h-50 w-full cursor-text px-4 pb-1 leading-normal whitespace-pre-wrap outline-none select-text [overflow-wrap:anywhere]"
        :class="large ? 'min-h-22 pt-4 text-base' : 'min-h-10 pt-3 text-sm'"
        @keydown="key"
        @input="look"
        @click="look"
        @keyup="onKeyUp"
        @paste="onPaste"
        @blur="typed = null"
      />
    </div>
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
