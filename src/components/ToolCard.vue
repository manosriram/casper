<script setup lang="ts">
import { ChevronDown, Loader, X } from "@lucide/vue";
import { computed } from "vue";
import type { ToolBody } from "@/backend";
import { look } from "@/tools";
import Diff from "./Diff.vue";

const props = defineProps<{ body: ToolBody; open: boolean; folder: string }>();
const l = computed(() => look(props.body, props.folder));
const ended = computed(() => props.body.output !== undefined);
const verb = computed(() => {
  if (props.open) return l.value.doing;
  if (!ended.value) return "Stopped";
  return props.body.failed ? "Failed" : l.value.done;
});
const count = (sign: string) => props.body.patch?.flatMap((h) => h.lines).filter((x) => x[0] === sign).length ?? 0;
</script>

<template>
  <details class="tool group rounded-md text-[13px] open:border">
    <summary class="flex h-8 list-none items-center gap-2 rounded-md px-2 text-muted-foreground hover:bg-accent [&::-webkit-details-marker]:hidden">
      <Loader v-if="open" class="size-3.5 shrink-0 animate-spin" />
      <X v-else-if="body.failed || !ended" class="size-3.5 shrink-0" />
      <component :is="l.icon" v-else class="size-3.5 shrink-0" />
      <span class="shrink-0">{{ verb }}</span>
      <code class="min-w-0 flex-1 truncate font-mono text-xs">{{ l.what }}</code>
      <span v-if="body.patch" class="shrink-0 tabular-nums">
        <span class="text-ok">+{{ count("+") }}</span> <span class="text-destructive">−{{ count("-") }}</span>
      </span>
      <ChevronDown class="size-3.5 shrink-0 transition-transform group-open:rotate-180" />
    </summary>
    <Diff v-if="body.patch" :hunks="body.patch" :path="l.what" class="max-h-120 border-t" />
    <pre v-else class="scroll max-h-80 cursor-auto border-t px-3 py-2 font-mono text-xs leading-5 whitespace-pre-wrap text-muted-foreground select-text [overflow-wrap:anywhere]"><template v-if="body.name === 'Bash'">$ {{ body.input.command }}
</template>{{ body.output || (open ? "Running…" : "No output") }}</pre>
  </details>
</template>
