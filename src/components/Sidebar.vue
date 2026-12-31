<script setup lang="ts">
import { ArrowLeft, CornerDownRight, PanelLeftClose, Pencil, Plus, Settings2, Trash2 } from "@lucide/vue";
import { computed, nextTick, ref } from "vue";
import { base, current, deleteThread, machineById, machines, open, renameThread, settings, short, threads, type Thread } from "@/backend";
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

const editing = ref<number | null>(null);
const draftTitle = ref("");
const confirmingDelete = ref<number | null>(null);

async function startRename(t: Thread) {
  editing.value = t.id;
  draftTitle.value = t.title;
  await nextTick();
  const el = document.getElementById(`rename-${t.id}`) as HTMLInputElement | null;
  el?.focus();
  el?.select();
}

async function commitRename(id: number) {
  if (editing.value !== id) return;
  const next = draftTitle.value.trim();
  editing.value = null;
  if (next) await renameThread(id, next).catch(console.error);
}

async function remove(id: number) {
  if (confirmingDelete.value !== id) {
    confirmingDelete.value = id;
    return;
  }
  confirmingDelete.value = null;
  await deleteThread(id).catch(console.error);
}

function subtitle(t: Thread) {
  const m = machineById(t.machine_id);
  if (machines.value.length > 1 && m) return `@${m.name}`;
  return base(t.folder);
}
</script>

<template>
  <aside class="flex w-60 shrink-0 flex-col bg-sidebar px-2 pb-2">
    <div class="flex h-11 shrink-0 items-center justify-end" data-tauri-drag-region>
      <button
        type="button"
        class="grid size-7 place-items-center rounded-md text-faint hover:bg-accent hover:text-foreground"
        aria-label="Hide sidebar"
        title="Hide sidebar (⌘B)"
        @click="prefs.sidebar = false"
      >
        <PanelLeftClose class="size-4" />
      </button>
    </div>
    <template v-if="settings">
      <button :class="item" @click="settings = null"><ArrowLeft class="size-4" />Threads</button>
      <nav class="mt-2" aria-label="Settings">
        <button
          v-for="tab in ['appearance', 'general', 'machines', 'providers', 'integrations', 'about'] as const"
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
          <div
            v-for="t in g.rows"
            :key="t.id"
            role="button"
            tabindex="0"
            class="group flex w-full cursor-default items-center gap-2 rounded-md px-2 text-left tracking-[-.01em] hover:bg-accent aria-[current]:bg-active aria-[current]:text-foreground"
            :class="[prefs.density === 'compact' ? 'h-7' : 'h-11', { 'text-muted-foreground': t.status === 'idle' }]"
            :aria-current="t.id === current ? 'page' : undefined"
            :title="`${t.title}\n${short(t.folder)}`"
            @click="editing !== t.id && open(t.id)"
            @keydown.enter.self="open(t.id)"
          >
            <ProviderIcon :provider="t.provider" />
            <input
              v-if="editing === t.id"
              :id="`rename-${t.id}`"
              v-model="draftTitle"
              class="h-6 min-w-0 flex-1 rounded bg-background px-1.5 text-xs text-foreground inset-ring inset-ring-faint"
              @click.stop
              @keydown.enter.prevent="commitRename(t.id)"
              @keydown.esc.prevent="editing = null"
              @blur="commitRename(t.id)"
            />
            <span v-else class="flex min-w-0 flex-1" :class="prefs.density === 'compact' ? 'items-baseline gap-1.5' : 'flex-col leading-[1.35]'">
              <span class="min-w-0 truncate" :class="{ 'flex-1': prefs.density === 'compact' }">
                <CornerDownRight v-if="t.parent" class="mr-1 inline size-3 text-faint" aria-label="Linked" />{{ t.title }}
              </span>
              <small class="shrink-0 truncate text-[11px] text-faint group-aria-[current]:text-muted-foreground" :class="{ 'max-w-20': prefs.density === 'compact' }">{{ subtitle(t) }}</small>
            </span>
            <span v-if="editing !== t.id" class="hidden shrink-0 items-center gap-0.5 group-hover:flex">
              <button
                type="button"
                class="grid size-5 place-items-center rounded text-faint hover:bg-active hover:text-foreground"
                aria-label="Rename thread"
                title="Rename"
                @click.stop="startRename(t)"
              >
                <Pencil class="size-3" />
              </button>
              <button
                type="button"
                class="grid size-5 place-items-center rounded text-faint hover:bg-del hover:text-destructive"
                :class="{ 'bg-del text-destructive': confirmingDelete === t.id }"
                :aria-label="confirmingDelete === t.id ? 'Confirm delete' : 'Delete thread'"
                :title="confirmingDelete === t.id ? 'Click again to delete' : 'Delete'"
                @click.stop="remove(t.id)"
                @blur="confirmingDelete = null"
              >
                <Trash2 class="size-3" />
              </button>
            </span>
            <span class="grid w-2 shrink-0 place-items-center group-hover:hidden"><Dot :status="t.status" /></span>
          </div>
        </section>
      </nav>
      <button :class="item" title="Settings (⌘,)" @click="settings = 'appearance'"><Settings2 class="size-4" />Settings</button>
    </template>
  </aside>
</template>
