<script setup lang="ts">
import { useEventListener, useResizeObserver } from "@vueuse/core";
import { computed, ref, useTemplateRef, watch } from "vue";
import { answer, items, send, setModel, short, stop, type Thread } from "@/backend";
import Composer from "./Composer.vue";
import Dot from "./Dot.vue";
import Markdown from "./Markdown.vue";
import ModelPicker from "./ModelPicker.vue";
import PermissionCard from "./PermissionCard.vue";
import ToolCard from "./ToolCard.vue";

const props = defineProps<{ thread: Thread }>();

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

const submit = (text: string) => { follow = true; return send(props.thread.id, text); };
</script>

<template>
  <section class="flex min-w-0 flex-1 flex-col">
    <header class="flex h-11 shrink-0 items-center gap-3 border-b px-6" data-tauri-drag-region>
      <h1 class="pointer-events-none truncate text-sm">{{ thread.title }}</h1>
      <span class="pointer-events-none shrink-0 truncate text-xs text-muted-foreground">{{ short(thread.folder) }}</span>
    </header>

    <div ref="view" class="scroll flex-1 px-6 pt-4 pb-2" @scroll.passive="scrolled">
      <div ref="column" class="mx-auto flex max-w-170 flex-col gap-3 text-sm leading-[1.55] [&>.tool+.tool]:-mt-3">
        <template v-for="i in shown" :key="i.id">
          <div v-if="i.kind === 'user'" class="mb-1 max-w-[85%] cursor-auto self-end rounded-lg bg-active px-3 py-2 whitespace-pre-wrap select-text [overflow-wrap:anywhere]">{{ i.body.text }}</div>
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
        placeholder="Reply"
        :busy="thread.status !== 'idle'"
        :submit="submit"
        class="max-w-170"
        @stop="attempt(stop(thread.id))"
      >
        <ModelPicker
          :model-value="thread.model"
          :disabled="thread.status !== 'idle'"
          @update:model-value="(m) => attempt(setModel(thread.id, m))"
        />
      </Composer>
    </div>
  </section>
</template>
