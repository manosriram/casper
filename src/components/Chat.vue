<script setup lang="ts">
import { useEventListener, useResizeObserver } from "@vueuse/core";
import { ArrowLeft, Columns2, PanelLeftOpen } from "@lucide/vue";
import { computed, ref, useTemplateRef, watch } from "vue";
import { answer, handOver, items, machineById, open, send, setModel, settings, short, stop, threads, type Choice, type Thread } from "@/backend";
import { prefs } from "@/prefs";
import { pieces } from "@/mentions";
import Composer from "./Composer.vue";
import Dot from "./Dot.vue";
import HandoffCard from "./HandoffCard.vue";
import LivePreview from "./LivePreview.vue";
import MachineIcon from "./MachineIcon.vue";
import Markdown from "./Markdown.vue";
import ModelPicker from "./ModelPicker.vue";
import PermissionCard from "./PermissionCard.vue";
import ProviderIcon from "./ProviderIcon.vue";
import ToolCard from "./ToolCard.vue";
import { Button } from "./ui/button";

const props = defineProps<{ thread: Thread }>();

const parent = computed(() => threads.value.find((t) => t.id === props.thread.parent));
const host = computed(() => machineById(props.thread.machine_id));
const asks = computed(() => items.value.filter((i) => i.kind === "permission" && i.open));
/** A tool that waits for permission is already on its card. */
const shown = computed(() => {
  const waiting = new Set(asks.value.map((i) => i.kind === "permission" && i.body.tool_id));
  return items.value.filter((i) => !(i.kind === "tool" && waiting.has(i.body.tool_id)));
});
const quiet = computed(() => props.thread.status === "working" && !items.value.some((i) => i.open));

const problem = ref("");
const attempt = (p: Promise<unknown>) => p.then(() => (problem.value = ""), (e) => (problem.value = String(e)));
const reply = (item: number, allow: boolean) => attempt(answer(props.thread.id, item, allow));

useEventListener(window, "keydown", (e) => {
  const allow = e.code === "KeyA" ? true : e.code === "KeyD" ? false : undefined;
  if (allow === undefined || !e.altKey || e.metaKey || e.ctrlKey || e.shiftKey || e.repeat || !asks.value.length) return;
  e.preventDefault(); // ⌥A would type å
  reply(asks.value[0].id, allow);
});

// Follow new output, unless the reader has scrolled up.
const view = useTemplateRef("view");
const column = useTemplateRef("column");
let follow = true;
const toEnd = () => { if (follow && view.value) view.value.scrollTop = view.value.scrollHeight; };
const scrolled = () => { const v = view.value; if (v) follow = v.scrollHeight - v.scrollTop - v.clientHeight < 40; };
useResizeObserver([column, view], toEnd);
watch(() => props.thread.id, () => { follow = true; problem.value = ""; });

const submit = (text: string, to: Choice[], starts: boolean) => {
  follow = true;
  return starts ? send(props.thread.id, text, to) : handOver(props.thread.id, to, text);
};

// ---- Live Preview ----
const previewOpen = ref(false);
const DEV_URL = /https?:\/\/(?:localhost|127\.0\.0\.1|0\.0\.0\.0):(\d{4,5})(\/[^\s"'`)\]]*)?/i;
const detectedPreview = computed<{ port: number; path: string } | null>(() => {
  for (let idx = items.value.length - 1; idx >= 0; idx--) {
    const it = items.value[idx];
    const hay =
      it.kind === "text"
        ? it.body.text
        : it.kind === "tool"
          ? (it.body.output ?? "")
          : "";
    const m = hay.match(DEV_URL);
    if (m) return { port: Number(m[1]), path: m[2] ?? "" };
  }
  return null;
});
watch(detectedPreview, (d, prev) => {
  if (d && !prev && prefs.autoPreview) previewOpen.value = true;
});

function startResize(e: PointerEvent) {
  const startX = e.clientX;
  const startW = prefs.previewWidth;
  const onMove = (ev: PointerEvent) => {
    const maxW = Math.round(window.innerWidth * 0.65);
    prefs.previewWidth = Math.max(300, Math.min(maxW, startW + (startX - ev.clientX)));
  };
  const onUp = () => {
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onUp);
  };
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
}
</script>

<template>
  <div class="flex min-w-0 flex-1">
  <section class="flex min-w-0 flex-1 flex-col">
    <header class="flex h-11 shrink-0 items-center gap-2 border-b pr-2" :class="prefs.sidebar ? 'pl-6' : 'pl-20'" data-tauri-drag-region>
      <button
        v-if="!prefs.sidebar"
        type="button"
        class="grid size-7 shrink-0 place-items-center rounded-md text-faint hover:bg-accent hover:text-foreground"
        aria-label="Show sidebar"
        title="Show sidebar (⌘B)"
        @click="prefs.sidebar = true"
      >
        <PanelLeftOpen class="size-4" />
      </button>
      <h1 class="pointer-events-none truncate text-sm">{{ thread.title }}</h1>
      <button
        v-if="host"
        type="button"
        class="inline-flex h-5.5 shrink-0 items-center gap-1.5 rounded-full bg-accent px-2 text-xs text-muted-foreground hover:bg-active hover:text-foreground"
        title="Open machine settings"
        @click="settings = 'machines'"
      >
        <span class="size-[7px] rounded-full" :class="host.online ? 'bg-ok' : 'border border-faint'" />
        @{{ host.name }}
      </button>
      <span class="pointer-events-none shrink-0 truncate px-2 text-xs text-muted-foreground">{{ short(thread.folder) }}</span>
      <span class="flex-1" />
      <Button
        type="button"
        variant="ghost"
        size="sm"
        class="shrink-0"
        :class="previewOpen ? 'bg-active text-foreground' : 'text-muted-foreground'"
        :aria-pressed="previewOpen"
        @click="previewOpen = !previewOpen"
      >
        <Columns2 class="size-3.5" />Live Preview
      </Button>
    </header>

    <div ref="view" class="scroll flex-1 px-6 pt-4 pb-2" @scroll.passive="scrolled">
      <div ref="column" class="mx-auto flex max-w-170 flex-col gap-3 text-(length:--msg) leading-[1.55] [&>.tool+.tool]:-mt-3">
        <Button v-if="parent" variant="ghost" size="sm" class="-ml-2 max-w-full self-start text-[13px]" @click="open(parent.id)">
          <ArrowLeft class="size-3.5" /><span class="truncate">Handed over from {{ parent.title }}, with its conversation</span>
        </Button>
        <template v-for="i in shown" :key="i.id">
          <div v-if="i.kind === 'user' || (i.kind === 'handoff' && !i.body.asked)" class="mb-1 max-w-[85%] cursor-auto self-end rounded-lg bg-active px-3 py-2 whitespace-pre-wrap select-text [overflow-wrap:anywhere]">
            <template v-for="(p, n) in pieces(i.body.text)" :key="n">
              <span
                v-if="p.model"
                class="mx-0.5 inline-flex items-center gap-1 rounded-md bg-popover px-1.5 py-0.5 align-baseline text-[0.9em] font-medium text-foreground ring-1 ring-border"
              ><ProviderIcon :provider="p.model.provider" class="size-3!" />{{ p.text }}</span>
              <span
                v-else-if="p.machine"
                class="mx-0.5 inline-flex items-center gap-1 rounded-md bg-popover px-1.5 py-0.5 align-baseline text-[0.9em] font-medium text-foreground ring-1 ring-border"
              ><MachineIcon :icon="p.machine.icon" class="size-3!" />{{ p.text }}</span>
              <template v-else>{{ p.text }}</template>
            </template>
          </div>
          <HandoffCard v-if="i.kind === 'handoff'" :id="i.body.thread" />
          <Markdown v-else-if="i.kind === 'text' && i.body.text" :text="i.body.text" :streaming="i.open" />
          <ToolCard v-else-if="i.kind === 'tool'" :body="i.body" :open="i.open" :folder="thread.folder" />
          <PermissionCard
            v-else-if="i.kind === 'permission'"
            :body="i.body"
            :open="i.open"
            :folder="thread.folder"
            :keys="i.id === asks[0]?.id"
            @answer="(allow) => reply(i.id, allow)"
          />
          <p v-else-if="i.kind === 'note'" class="text-[13px] whitespace-pre-wrap select-text" :class="i.body.error ? 'text-destructive' : 'text-muted-foreground'">{{ i.body.text }}</p>
        </template>
        <p v-if="quiet" class="flex h-8 items-center gap-2 px-2 text-[13px] text-muted-foreground"><Dot status="working" />Working</p>
        <p v-if="problem" role="alert" class="text-[13px] text-destructive">{{ problem }}</p>
      </div>
    </div>

    <div class="shrink-0 px-6 pt-2 pb-4">
      <Composer
        :draft="String(thread.id)"
        placeholder="Reply, or type @ for a model or machine"
        hands-over
        :own="thread"
        :machine-id="thread.machine_id"
        :busy="thread.status !== 'idle'"
        :submit="submit"
        class="max-w-170"
        @stop="attempt(stop(thread.id))"
      >
        <ModelPicker
          :model-value="thread"
          :only="thread.provider"
          :machine-id="thread.machine_id"
          :disabled="thread.status !== 'idle'"
          @update:model-value="(p) => p && attempt(setModel(thread.id, p.model))"
        />
      </Composer>
    </div>
  </section>
  <template v-if="previewOpen">
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label="Resize preview"
      class="group -mx-1 z-10 flex w-2.5 shrink-0 cursor-col-resize justify-center select-none"
      @pointerdown="startResize"
    >
      <span class="h-full w-px bg-border transition-all group-hover:w-[3px] group-hover:bg-live" />
    </div>
    <LivePreview
      :machine-id="thread.machine_id"
      :detected="detectedPreview"
      :style="{ width: `${prefs.previewWidth}px` }"
      class="shrink-0"
      @close="previewOpen = false"
    />
  </template>
  </div>
</template>
