<script setup lang="ts">
import { models } from "@/backend";
import ClaudeIcon from "./ClaudeIcon.vue";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "./ui/select";

defineProps<{ disabled?: boolean }>();
const model = defineModel<string>({ required: true });
const label = (m: string) => `Claude ${m[0].toUpperCase()}${m.slice(1)}`;
</script>

<template>
  <Select v-model="model" :disabled="disabled">
    <SelectTrigger aria-label="Model"><ClaudeIcon /><SelectValue>{{ label(model) }}</SelectValue></SelectTrigger>
    <SelectContent>
      <SelectItem v-for="m in models" :key="m" :value="m" class="text-[13px]">{{ label(m) }}</SelectItem>
    </SelectContent>
  </Select>
</template>
