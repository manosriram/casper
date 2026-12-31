<script setup lang="ts">
import { Plus } from "@lucide/vue";
import { computed } from "vue";
import { base, current, open, short, threads } from "@/backend";
import ClaudeIcon from "./ClaudeIcon.vue";
import Dot from "./Dot.vue";

const groups = computed(() =>
  (
    [
      ["permission", "Needs you"],
      ["working", "Working"],
      ["idle", "Recent"],
    ] as const
  )
    .map(([status, label]) => ({ status, label, rows: threads.value.filter((t) => t.status === status) }))
    .filter((g) => g.rows.length),
);
</script>

<template>
  <aside class="flex w-60 shrink-0 flex-col bg-sidebar px-2 pb-2">
    <div class="h-11 shrink-0" data-tauri-drag-region />
    <button
      class="flex h-8 shrink-0 items-center gap-2 rounded-md px-2 text-muted-foreground hover:bg-accent hover:text-foreground aria-[current]:bg-active aria-[current]:text-foreground"
      :aria-current="current === null ? 'page' : undefined"
      @click="open(null)"
    >
      <Plus class="size-4" />New Thread<kbd class="ml-auto font-sans text-[11px] text-faint">⌘N</kbd>
    </button>
    <nav class="scroll mt-1 flex-1" aria-label="Threads">
      <section v-for="g in groups" :key="g.status">
        <h2 class="px-2 pt-3 pb-1 text-[11px] font-normal text-faint">
          {{ g.status === "idle" ? g.label : `${g.label} ${g.rows.length}` }}
        </h2>
        <button
          v-for="t in g.rows"
          :key="t.id"
          class="flex h-7 w-full items-center gap-2 rounded-md px-2 text-left tracking-[-.01em] hover:bg-accent aria-[current]:bg-active aria-[current]:text-foreground"
          :class="{ 'text-muted-foreground': t.status === 'idle' }"
          :aria-current="t.id === current ? 'page' : undefined"
          :title="`${t.title}\n${short(t.folder)}`"
          @click="open(t.id)"
        >
          <ClaudeIcon />
          <span class="min-w-0 flex-1 truncate">{{ t.title }}</span>
          <small class="max-w-20 shrink-0 truncate text-[11px] text-faint">{{ base(t.folder) }}</small>
          <span class="grid w-2 shrink-0 place-items-center"><Dot :status="t.status" /></span>
        </button>
      </section>
    </nav>
  </aside>
</template>
