<script setup lang="ts">
import type { Status } from "@/backend";
defineProps<{ status: Status }>();
</script>

<template>
  <span
    v-if="status !== 'idle'"
    role="img"
    :aria-label="status === 'permission' ? 'Needs permission' : 'Working'"
    class="size-[7px] shrink-0 rounded-full"
    :class="status === 'permission' ? 'bg-wait ring-3 ring-wait-line' : 'bg-live animate-pulse-slow'"
  />
</template>
