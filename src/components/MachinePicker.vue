<script setup lang="ts">
import { ChevronDown } from "@lucide/vue";
import { DropdownMenuContent, DropdownMenuItem, DropdownMenuPortal, DropdownMenuRoot, DropdownMenuTrigger } from "reka-ui";
import { computed } from "vue";
import { machineById, machines } from "@/backend";
import MachineIcon from "./MachineIcon.vue";
import { Button } from "./ui/button";

const props = defineProps<{ modelValue?: number | null; disabled?: boolean }>();
const emit = defineEmits<{ "update:modelValue": [id: number] }>();

const selected = computed(() => machineById(props.modelValue));
</script>

<template>
  <DropdownMenuRoot>
    <DropdownMenuTrigger as-child>
      <Button type="button" variant="ghost" size="sm" :disabled="disabled || !machines.length" class="min-w-0 shrink" aria-label="Machine">
        <MachineIcon :icon="selected?.icon" />
        <span class="truncate">{{ selected ? `@${selected.name}` : "This machine" }}</span>
        <ChevronDown class="size-3" />
      </Button>
    </DropdownMenuTrigger>
    <DropdownMenuPortal>
      <DropdownMenuContent
        align="start"
        :side-offset="4"
        class="scroll z-50 max-h-72 min-w-48 rounded-lg bg-popover p-1 text-[13px] text-popover-foreground shadow-md ring-1 ring-border"
      >
        <DropdownMenuItem
          v-for="m in machines"
          :key="m.id"
          :disabled="!m.online"
          class="flex h-7 cursor-default items-center gap-2 rounded-md px-2.5 outline-none data-[disabled]:opacity-45 data-[highlighted]:bg-accent"
          @select="emit('update:modelValue', m.id)"
        >
          <span class="size-1.5 shrink-0 rounded-full" :class="m.online ? 'bg-ok' : 'border border-faint'" />
          <MachineIcon :icon="m.icon" />
          <span class="min-w-0 flex-1 truncate">@{{ m.name }}</span>
          <span v-if="m.online" class="shrink-0 text-[11px] text-faint tabular-nums">{{ m.active_agents }} active</span>
          <span v-else class="shrink-0 text-[11px] text-faint">Offline</span>
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenuPortal>
  </DropdownMenuRoot>
</template>
