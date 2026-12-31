<script setup lang="ts">
import { Check, ChevronDown, Search } from "@lucide/vue";
import { PopoverContent, PopoverPortal, PopoverRoot, PopoverTrigger } from "reka-ui";
import { computed, nextTick, ref, useTemplateRef, watch } from "vue";
import { choicesFor, nameOf, providersFor, threads, type Choice, type Pick, type Provider } from "@/backend";
import { is, tidy } from "@/mentions";
import ProviderIcon from "./ProviderIcon.vue";
import { Button } from "./ui/button";

/** `only` limits the list to one CLI: a conversation can't move to another. */
const props = defineProps<{ disabled?: boolean; only?: Provider; machineId?: number | null }>();
const pick = defineModel<Pick | undefined>({ required: true });

const open = ref(false);
const query = ref("");
const filter = ref<Provider | "all">("all");
const expanded = ref<Record<string, boolean>>({});
const active = ref(0);
const search = useTemplateRef("search");

const list = computed(() => providersFor(props.machineId).filter((p) => !props.only || p.id === props.only));
const available = computed(() => choicesFor(props.machineId).filter((c) => !props.only || c.provider === props.only));

const recent = computed<Choice[]>(() => {
  const seen = new Set<string>();
  const out: Choice[] = [];
  for (const t of threads.value) {
    if (props.only && t.provider !== props.only) continue;
    const match = available.value.find((c) => is(c, t));
    if (!match) continue;
    const k = `${match.provider}:${match.model}`;
    if (seen.has(k)) continue;
    seen.add(k);
    out.push(match);
    if (out.length >= 4) break;
  }
  return out;
});

const showRecent = computed(() => !query.value.trim() && filter.value === "all" && recent.value.length > 0);

const groups = computed(() => {
  const q = tidy(query.value.trim());
  const activeProviders = list.value.filter((p) => filter.value === "all" || p.id === filter.value);
  return activeProviders
    .map((p) => {
      const allRows = available.value.filter((c) => c.provider === p.id);
      const rows = q
        ? allRows.filter((c) => [c.name, c.handle, c.model, c.alias ?? "", p.name].some((s) => tidy(s).includes(q)))
        : allRows;
      const limit = q || props.only || filter.value !== "all" || expanded.value[p.id] ? rows.length : 5;
      return {
        id: p.id,
        name: p.name,
        rows: rows.slice(0, limit),
        hidden: Math.max(0, rows.length - limit),
      };
    })
    .filter((g) => g.rows.length);
});

/** Flat ordered list of visible selectable choices for keyboard up/down navigation. */
const flat = computed<Choice[]>(() => [
  ...(showRecent.value ? recent.value : []),
  ...groups.value.flatMap((g) => g.rows),
]);

function groupOffset(gi: number): number {
  let offset = showRecent.value ? recent.value.length : 0;
  for (let i = 0; i < gi; i++) offset += groups.value[i].rows.length;
  return offset;
}

const cli = (id: Provider) => providersFor(props.machineId).find((p) => p.id === id)?.name ?? id;

function select(c: Choice) {
  pick.value = { provider: c.provider, model: c.model };
  open.value = false;
}

function onSearchKey(e: KeyboardEvent) {
  const n = flat.value.length;
  if (!n) return;
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    active.value = (active.value + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
    nextTick(() => document.getElementById(`picker-opt-${active.value}`)?.scrollIntoView({ block: "nearest" }));
  } else if (e.key === "Enter") {
    e.preventDefault();
    if (flat.value[active.value]) select(flat.value[active.value]);
  }
}

watch([query, filter], () => {
  active.value = 0;
});

watch(open, async (on) => {
  if (!on) return;
  query.value = "";
  filter.value = props.only ?? "all";
  expanded.value = {};
  active.value = 0;
  await nextTick();
  search.value?.focus();
});
</script>

<template>
  <PopoverRoot v-model:open="open">
    <PopoverTrigger as-child>
      <Button type="button" variant="ghost" size="sm" :disabled="disabled || !available.length" class="min-w-0 max-w-full shrink" aria-label="Model">
        <ProviderIcon v-if="pick" :provider="pick.provider" />
        <span class="truncate">{{ pick ? `${cli(pick.provider)} · ${nameOf(pick.provider, pick.model)}` : "No models yet" }}</span>
        <ChevronDown class="size-3 shrink-0" />
      </Button>
    </PopoverTrigger>
    <PopoverPortal>
      <PopoverContent
        align="start"
        :side-offset="4"
        class="z-50 flex w-72 flex-col overflow-hidden rounded-lg bg-popover text-[13px] text-popover-foreground shadow-md ring-1 ring-border"
      >
        <div class="flex items-center gap-2 border-b px-2.5 py-2">
          <Search class="size-3.5 shrink-0 text-faint" />
          <input
            ref="search"
            v-model="query"
            placeholder="Search models…"
            aria-label="Search models"
            aria-autocomplete="list"
            :aria-activedescendant="flat.length ? `picker-opt-${active}` : undefined"
            spellcheck="false"
            class="h-6 min-w-0 flex-1 bg-transparent text-xs text-foreground placeholder:text-faint outline-none"
            @keydown="onSearchKey"
          />
        </div>
        <div v-if="!only && list.length > 1 && !query.trim()" class="flex items-center gap-1 border-b px-2 py-1.5">
          <button
            type="button"
            class="rounded-md px-2 py-0.5 text-[11px] transition-colors"
            :class="filter === 'all' ? 'bg-active font-medium text-foreground' : 'text-muted-foreground hover:bg-accent'"
            @click="filter = 'all'"
          >
            All
          </button>
          <button
            v-for="p in list"
            :key="p.id"
            type="button"
            class="inline-flex items-center gap-1 rounded-md px-2 py-0.5 text-[11px] transition-colors"
            :class="filter === p.id ? 'bg-active font-medium text-foreground' : 'text-muted-foreground hover:bg-accent'"
            @click="filter = p.id"
          >
            <ProviderIcon :provider="p.id" class="size-3!" />{{ p.name.split(" ")[0] }}
          </button>
        </div>
        <div role="listbox" aria-label="Models" class="scroll max-h-72 p-1">
          <template v-if="showRecent">
            <div class="px-2.5 py-1 text-[11px] text-faint">Recent</div>
            <button
              v-for="(c, i) in recent"
              :id="`picker-opt-${i}`"
              :key="`r:${c.provider}:${c.model}`"
              type="button"
              role="option"
              :aria-selected="active === i"
              class="flex h-7 w-full items-center gap-2 rounded-md px-2.5 text-left aria-selected:bg-active"
              @mousemove="active = i"
              @click="select(c)"
            >
              <ProviderIcon :provider="c.provider" />
              <span class="min-w-0 flex-1 truncate">{{ c.name }}</span>
              <Check v-if="pick && is(c, pick)" class="size-3.5 shrink-0 text-live" />
            </button>
          </template>
          <template v-for="(g, gi) in groups" :key="g.id">
            <div class="px-2.5 pt-2 pb-1 text-[11px] text-faint first:pt-1">{{ g.name }}</div>
            <button
              v-for="(c, ci) in g.rows"
              :id="`picker-opt-${groupOffset(gi) + ci}`"
              :key="`${c.provider}:${c.model}`"
              type="button"
              role="option"
              :aria-selected="active === groupOffset(gi) + ci"
              class="flex h-7 w-full items-center gap-2 rounded-md px-2.5 text-left aria-selected:bg-active"
              @mousemove="active = groupOffset(gi) + ci"
              @click="select(c)"
            >
              <ProviderIcon :provider="c.provider" />
              <span class="min-w-0 flex-1 truncate">{{ c.name }}</span>
              <Check v-if="pick && is(c, pick)" class="size-3.5 shrink-0 text-live" />
            </button>
            <button
              v-if="g.hidden > 0"
              type="button"
              class="flex h-6.5 w-full items-center px-2.5 text-left text-[11px] text-muted-foreground hover:text-foreground"
              @click="expanded[g.id] = true"
            >
              Show {{ g.hidden }} more…
            </button>
          </template>
          <p v-if="!groups.length" class="px-3 py-4 text-center text-xs text-muted-foreground">No matching models.</p>
        </div>
      </PopoverContent>
    </PopoverPortal>
  </PopoverRoot>
</template>
