<script setup lang="ts">
import type { MachineIconName } from "@/backend";

defineProps<{ icon?: MachineIconName | string }>();
</script>

<template>
  <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" class="size-3.5 shrink-0" aria-hidden="true">
    <template v-if="icon === 'mac-mini'">
      <rect x="1.8" y="5" width="12.4" height="6.5" rx="2" />
      <path d="M4.7 8.25h.01M7 8.25h.01M11.3 8.25h.01" />
    </template>
    <template v-else-if="icon === 'macbook'">
      <rect x="3.3" y="3" width="9.4" height="7" rx="1.2" />
      <path d="M1.5 12.7h13" />
    </template>
    <template v-else-if="icon === 'server'">
      <rect x="2.5" y="2" width="11" height="4.6" rx="1.3" />
      <rect x="2.5" y="9.4" width="11" height="4.6" rx="1.3" />
      <path d="M5 4.3h.01M8.5 4.3H11M5 11.7h.01M8.5 11.7H11" />
    </template>
    <template v-else-if="icon === 'android'">
      <path d="M2 12a6 6 0 0 1 12 0zM4.5 7.1 3.2 4.8M11.5 7.1l1.3-2.3M5.8 9.8h.01M10.2 9.8h.01" />
    </template>
    <template v-else>
      <rect x="2" y="3" width="12" height="8" rx="1.5" />
      <path d="M6 13.5h4" />
    </template>
  </svg>
</template>
