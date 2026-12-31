<script setup lang="ts" generic="T extends string | number">
defineProps<{ label: string; options: [T, string][] }>();
const value = defineModel<T>({ required: true });
</script>

<template>
  <div role="group" :aria-label="label" class="flex gap-0.5 rounded-md bg-active p-0.5">
    <button
      v-for="[v, text] in options"
      :key="v"
      class="h-6.5 rounded-[6px] px-3 text-muted-foreground whitespace-nowrap aria-pressed:bg-thumb aria-pressed:text-foreground aria-pressed:shadow-[0_1px_2px_#0003]"
      :aria-pressed="value === v"
      @click="value = v"
    >{{ text }}</button>
  </div>
</template>
