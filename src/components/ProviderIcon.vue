<script setup lang="ts">
import type { Provider } from "@/backend";
defineProps<{ provider: Provider }>();
</script>

<template>
  <svg viewBox="0 0 16 16" class="size-3.5 shrink-0" fill="none" stroke="currentColor" stroke-linecap="round" aria-hidden="true">
    <path v-if="provider === 'claude'" class="text-claude" stroke-width="1.7" d="M8 1.5v13M1.5 8h13M3.4 3.4l9.2 9.2M12.6 3.4l-9.2 9.2" />
    <template v-else-if="provider === 'opencode'">
      <path stroke-width="2" d="M3.5 2h9v12h-9z" /><path fill="currentColor" stroke="none" d="M6.5 8h3v3h-3z" />
    </template>
    <path v-else class="text-live" stroke-width="2.2" d="M2 13.5C4.6 13.5 5.6 3 8 3s3.4 10.500 6 10.500" />
  </svg>
</template>
