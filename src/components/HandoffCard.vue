<script setup lang="ts">
import { Check } from "@lucide/vue";
import { computed } from "vue";
import { nameOf, open, threads } from "@/backend";
import Dot from "./Dot.vue";
import ProviderIcon from "./ProviderIcon.vue";

const props = defineProps<{ id: number }>();
const t = computed(() => threads.value.find((t) => t.id === props.id));
</script>

<template>
  <button v-if="t" class="w-full rounded-lg p-3 inset-ring inset-ring-border text-left text-[13px] hover:bg-accent" @click="open(t.id)">
    <span class="flex items-center gap-2">
      <ProviderIcon :provider="t.provider" class="mr-0.5" />
      <strong class="shrink-0">{{ nameOf(t.provider, t.model) }}</strong>
      <span class="min-w-0 flex-1 truncate text-muted-foreground">{{ t.title }}</span>
      <span class="flex shrink-0 items-center gap-2 text-xs text-muted-foreground">
        <Check v-if="t.status === 'idle'" class="size-3.5 text-ok" /><Dot v-else :status="t.status" />
        {{ { permission: "Needs permission", working: "Working", idle: "Done" }[t.status] }}
      </span>
    </span>
    <span v-if="t.last" class="mt-1 block truncate pl-6 text-muted-foreground">{{ t.last }}</span>
  </button>
</template>
