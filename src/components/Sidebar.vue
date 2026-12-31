<script setup lang="ts">
import { ArrowLeft, CornerDownRight, Plus, Settings2 } from "@lucide/vue";
import { computed } from "vue";
import { base, current, open, settings, short, threads } from "@/backend";
import { prefs } from "@/prefs";
import Dot from "./Dot.vue";
import ProviderIcon from "./ProviderIcon.vue";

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
const item =
  "group flex h-8 w-full shrink-0 items-center gap-2 rounded-md px-2 text-muted-foreground hover:bg-accent hover:text-foreground aria-[current]:bg-active aria-[current]:text-foreground";
</script>

<template>
  <aside class="flex w-60 shrink-0 flex-col bg-sidebar px-2 pb-2">
    <div class="h-11 shrink-0" data-tauri-drag-region />
    <template v-if="settings">
      <button :class="item" @click="settings = null"><ArrowLeft class="size-4" />Threads</button>
      <nav class="mt-2" aria-label="Settings">
        <button
          v-for="tab in ['appearance', 'general', 'providers', 'about'] as const"
          :key="tab"
          :class="item"
          class="capitalize"
          :aria-current="tab === settings ? 'page' : undefined"
          @click="settings = tab"
        >{{ tab }}</button>
      </nav>
    </template>
    <template v-else>
    <button
      :class="item"
      :aria-current="current === null ? 'page' : undefined"
      @click="open(null)"
    >
      <Plus class="size-4" />New Thread<kbd class="ml-auto font-sans text-[11px] text-faint group-aria-[current]:text-muted-foreground">⌘N</kbd>
    </button>
    <nav class="scroll mt-1 mb-2 flex-1" aria-label="Threads">
      <section v-for="g in groups" :key="g.status">
        <h2 class="px-2 pt-3 pb-1 text-[11px] font-normal text-faint">
          {{ g.status === "idle" ? g.label : `${g.label} ${g.rows.length}` }}
        </h2>
        <button
          v-for="t in g.rows"
          :key="t.id"
          class="group flex w-full items-center gap-2 rounded-md px-2 text-left tracking-[-.01em] hover:bg-accent aria-[current]:bg-active aria-[current]:text-foreground"
          :class="[prefs.density === 'compact' ? 'h-7' : 'h-11', { 'text-muted-foreground': t.status === 'idle' }]"
          :aria-current="t.id === current ? 'page' : undefined"
          :title="`${t.title}\n${short(t.folder)}`"
          @click="open(t.id)"
        >
          <ProviderIcon :provider="t.provider" />
          <span class="flex min-w-0 flex-1" :class="prefs.density === 'compact' ? 'items-baseline gap-1.5' : 'flex-col leading-[1.35]'">
            <span class="min-w-0 truncate" :class="{ 'flex-1': prefs.density === 'compact' }">
              <CornerDownRight v-if="t.parent" class="mr-1 inline size-3 text-faint" aria-label="Linked" />{{ t.title }}
            </span>
            <small class="shrink-0 truncate text-[11px] text-faint group-aria-[current]:text-muted-foreground" :class="{ 'max-w-20': prefs.density === 'compact' }">{{ base(t.folder) }}</small>
          </span>
          <span class="grid w-2 shrink-0 place-items-center"><Dot :status="t.status" /></span>
        </button>
      </section>
    </nav>
    <button :class="item" title="Settings (⌘,)" @click="settings = 'appearance'"><Settings2 class="size-4" />Settings</button>
    </template>
  </aside>
</template>
