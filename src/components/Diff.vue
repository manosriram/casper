<script setup lang="ts">
import { computed } from "vue";
import type { Hunk } from "@/backend";
import { langOf, tokens } from "@/highlight";

const props = defineProps<{ hunks: Hunk[]; path?: string }>();

const rows = computed(() =>
  props.hunks.map((h) => {
    let [before, after] = [h.oldStart, h.newStart];
    const colours = tokens(h.lines.map((l) => l.slice(1)).join("\n"), langOf(h.path ?? props.path));
    const lines = h.lines
      .map((line, i) => {
        const sign = line[0];
        const n = sign === "-" ? before : after;
        if (sign !== "+" && before !== undefined) before++;
        if (sign !== "-" && after !== undefined) after++;
        return { sign, n, text: line.slice(1), parts: colours?.[i] };
      })
      .filter((r) => r.sign !== "\\"); // "\ No newline at end of file"
    return { path: h.path, lines };
  }),
);
</script>

<template>
  <div class="scroll cursor-auto py-1 font-mono text-xs leading-5 select-text">
    <div v-for="(hunk, h) in rows" :key="h" class="w-max min-w-full" :class="{ 'mt-1 border-t pt-1': h }">
      <p v-if="hunk.path" class="px-3 text-muted-foreground">{{ hunk.path }}</p>
      <div
        v-for="(r, i) in hunk.lines"
        :key="i"
        class="flex pr-3 whitespace-pre"
        :class="{ 'bg-add': r.sign === '+', 'bg-del': r.sign === '-' }"
      >
        <span v-if="r.n !== undefined" class="w-10 shrink-0 pr-2 text-right text-faint select-none">{{ r.n }}</span>
        <span
          class="w-5 shrink-0"
          :class="{ 'text-ok': r.sign === '+', 'text-destructive': r.sign === '-' }"
        >{{ r.sign === "-" ? "−" : r.sign }}</span>
        <span v-if="r.parts"><span v-for="(p, j) in r.parts" :key="j" class="shiki-token" :style="p.htmlStyle">{{ p.content }}</span></span>
        <span v-else>{{ r.text }}</span>
      </div>
    </div>
  </div>
</template>
