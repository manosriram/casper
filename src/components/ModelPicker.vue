<script setup lang="ts">
import { computed } from "vue";
import { choicesFor, nameOf, providersFor, type Pick, type Provider } from "@/backend";
import { is } from "@/mentions";
import ProviderIcon from "./ProviderIcon.vue";
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectTrigger, SelectValue } from "./ui/select";

/** `only` limits the list to one CLI: a conversation can't move to another. */
const props = defineProps<{ disabled?: boolean; only?: Provider; machineId?: number | null }>();
const pick = defineModel<Pick | undefined>({ required: true });

const list = computed(() => providersFor(props.machineId));
const available = computed(() => choicesFor(props.machineId));
const groups = computed(() =>
  list.value
    .filter((p) => !props.only || p.id === props.only)
    .map((p) => ({ ...p, rows: available.value.filter((c) => c.provider === p.id) }))
    .filter((p) => p.rows.length),
);
const cli = (id: Provider) => list.value.find((p) => p.id === id)?.name ?? id;
const key = computed({
  get: () => {
    const p = pick.value;
    return p && `${p.provider} ${available.value.find((c) => is(c, p))?.model ?? p.model}`;
  },
  set: (v) => {
    const [provider, model] = (v ?? "").split(" ");
    if (model) pick.value = { provider: provider as Provider, model };
  },
});
</script>

<template>
  <Select v-model="key" :disabled="disabled || !groups.length">
    <SelectTrigger class="max-w-full" aria-label="Model">
      <ProviderIcon v-if="pick" :provider="pick.provider" />
      <SelectValue class="truncate">{{ pick ? `${cli(pick.provider)} · ${nameOf(pick.provider, pick.model)}` : "No models yet" }}</SelectValue>
    </SelectTrigger>
    <SelectContent class="max-h-80">
      <SelectGroup v-for="g in groups" :key="g.id">
        <SelectLabel class="px-3 py-1 text-[11px] text-faint">{{ g.name }}</SelectLabel>
        <SelectItem v-for="c in g.rows" :key="c.model" :value="`${c.provider} ${c.model}`" class="h-7 rounded-md py-0 pl-3 text-[13px] focus:bg-active">{{ c.name }}</SelectItem>
      </SelectGroup>
    </SelectContent>
  </Select>
</template>
