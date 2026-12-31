<script setup lang="ts">
import { ChevronDown, ChevronRight, Folder, LoaderCircle, PanelLeftOpen } from "@lucide/vue";
import { computed, nextTick, ref, useTemplateRef, watch } from "vue";
import { completeFolder, create, localMachine, open, short, threads, type Choice, type Pick } from "@/backend";
import { prefs } from "@/prefs";
import { startWith } from "@/start";
import Composer from "./Composer.vue";
import MachinePicker from "./MachinePicker.vue";
import ModelPicker from "./ModelPicker.vue";
import { Button } from "./ui/button";

const chosenMachine = ref<number | null>(null);
const machineId = computed({
  get: () => chosenMachine.value ?? prefs.defaultMachine ?? localMachine.value?.id ?? null,
  set: (id: number | null) => {
    chosenMachine.value = id;
    const prev = threads.value.find((t) => t.machine_id === id)?.folder;
    folder.value = prev ?? "";
    inside.value = [];
    if (picking.value) loadFolders(typed.value);
  },
});
const recent = computed(() =>
  [...new Set(threads.value.filter((t) => !machineId.value || t.machine_id === machineId.value).map((t) => t.folder))].slice(0, 6),
);
const chosen = ref<Pick>();
const model = computed({ get: () => chosen.value ?? startWith(), set: (v) => (chosen.value = v) });
const folder = ref(recent.value[0] ?? "");
const picking = ref(false);
const typed = ref("");
const inside = ref<string[]>([]);
const loadingFolders = ref(false);
const active = ref(0);
const problem = ref("");
const path = useTemplateRef("path");
let req = 0;

const plain = (f: string) => short(f.trim()).replace(/(.)\/+$/, "$1");
/** What's typed, then folders used before, then the ones it could go on to. */
const rows = computed(() => {
  const q = plain(typed.value);
  const used = recent.value.filter((f) => short(f).toLowerCase().includes(q.toLowerCase()) || f.toLowerCase().includes(q.toLowerCase()));
  const more = inside.value.filter((f) => !used.includes(f) && short(f) !== q);
  const own = /^[~/]/.test(q) && !used.some((f) => short(f) === q) ? [q] : [];
  return [
    ...own.map((path) => ({ path, note: "Use this path" })),
    ...used.map((path) => ({ path, note: "Recent" })),
    ...more.map((path) => ({ path, note: "" })),
  ];
});
const shown = (f: string) => (typed.value.trim().startsWith("~") ? short(f) : f);

async function loadFolders(v: string) {
  const id = ++req;
  loadingFolders.value = true;
  try {
    const found = await completeFolder(v, machineId.value).catch(() => []);
    if (id === req) inside.value = found;
  } finally {
    if (id === req) loadingFolders.value = false;
  }
}

watch(typed, (v) => {
  active.value = 0;
  problem.value = "";
  if (picking.value) loadFolders(v);
});

async function toggle(on = !picking.value) {
  picking.value = on;
  if (!on) return;
  typed.value = "";
  active.value = 0;
  problem.value = "";
  loadFolders("");
  await nextTick();
  path.value?.focus();
}
function pick(f: string) {
  folder.value = f;
  picking.value = false;
}
/** Goes on inside a folder. */
function step(f: string) {
  typed.value = `${shown(f).replace(/\/+$/, "")}/`;
  path.value?.focus();
}
function onKey(e: KeyboardEvent) {
  const n = rows.value.length;
  if ((e.key === "ArrowDown" || e.key === "ArrowUp") && n) {
    active.value = (active.value + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
    nextTick(() => document.getElementById(`folder-${active.value}`)?.scrollIntoView({ block: "nearest" }));
  } else if (e.key === "Tab" && !e.shiftKey && n) {
    const at = rows.value[active.value];
    const next = at.note === "Use this path" ? rows.value.find((r) => !r.note) : undefined;
    step((next ?? at).path);
  } else if (e.key === "Enter") {
    if (n) pick(rows.value[active.value].path);
    else problem.value = "Start the path with / or ~";
  } else return;
  e.preventDefault();
}
async function submit(text: string, then: Choice[]) {
  if (picking.value && /^[~/]/.test(typed.value.trim())) pick(rows.value[active.value].path);
  if (!folder.value) {
    toggle(true);
    throw "Choose the folder to work in.";
  }
  if (!model.value) throw "No CLI is ready. Check Providers in Settings.";
  const id = await create(folder.value, model.value, text, then, machineId.value);
  open(id);
}
</script>

<template>
  <section class="relative flex min-w-0 flex-1 flex-col">
    <div class="absolute inset-x-0 top-0 flex h-11 items-center" :class="prefs.sidebar ? 'px-4' : 'pl-20'" data-tauri-drag-region>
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
    </div>
    <div class="scroll flex min-h-0 flex-1 flex-col items-center p-6">
      <div class="shrink basis-[34%]" />
      <Composer
        draft="new"
        large
        placeholder="What should the agent do?"
        :own="model"
        :machine-id="machineId"
        pick-machine
        :submit="submit"
        class="max-w-160 shrink-0"
        @pick-machine="(id) => (machineId = id)"
      >
        <ModelPicker v-model="model" :machine-id="machineId" />
        <MachinePicker v-model="machineId" />
        <Button type="button" variant="ghost" size="sm" class="min-w-0 shrink" :aria-expanded="picking" aria-label="Folder" @click="toggle()">
          <Folder class="size-3.5" /><span class="truncate">{{ folder ? short(folder) : "Choose folder" }}</span><ChevronDown class="size-3" />
        </Button>
        <template #panel>
          <div v-if="picking" class="border-t p-1" @keydown.esc="picking = false">
            <input
              ref="path"
              v-model="typed"
              aria-label="Folder path"
              role="combobox"
              aria-autocomplete="list"
              aria-controls="folders"
              :aria-expanded="!!rows.length"
              :aria-activedescendant="rows.length ? `folder-${active}` : undefined"
              placeholder="Type or paste a path"
              spellcheck="false"
              autocapitalize="off"
              autocorrect="off"
              class="h-8 w-full rounded-md px-3 font-mono text-[12.5px] inset-ring inset-ring-input placeholder:text-faint focus:inset-ring-faint"
              @keydown="onKey"
            />
            <p v-if="problem" role="alert" class="px-3 py-1 text-xs text-destructive">{{ problem }}</p>
            <p v-if="loadingFolders && !rows.length" class="flex items-center gap-2 px-3 py-2 text-xs text-muted-foreground">
              <LoaderCircle class="size-3.5 animate-spin" />Loading folders…
            </p>
            <div id="folders" role="listbox" aria-label="Folders" class="scroll mt-1 max-h-56">
              <div
                v-for="(r, i) in rows"
                :id="`folder-${i}`"
                :key="r.path"
                role="option"
                :aria-selected="i === active"
                class="flex h-7 cursor-pointer items-center gap-2 rounded-md px-3 aria-selected:bg-active"
                @mousemove="active = i"
                @mousedown.prevent="pick(r.path)"
              >
                <Folder class="size-3.5 shrink-0" />
                <span class="min-w-0 flex-1 truncate font-mono text-xs">{{ shown(r.path) }}</span>
                <small v-if="r.note" class="shrink-0 text-xs text-muted-foreground">{{ r.note }}</small>
                <button
                  v-else
                  type="button"
                  tabindex="-1"
                  aria-label="Open folder"
                  title="Browse inside (Tab)"
                  class="-mr-1.5 grid size-5 shrink-0 place-items-center rounded text-faint hover:bg-accent hover:text-foreground"
                  @mousedown.stop.prevent="step(r.path)"
                >
                  <ChevronRight class="size-3" />
                </button>
              </div>
            </div>
          </div>
        </template>
      </Composer>
    </div>
  </section>
</template>
