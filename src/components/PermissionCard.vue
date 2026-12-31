<script setup lang="ts">
import { Check, ShieldAlert, X } from "@lucide/vue";
import { computed } from "vue";
import type { PermissionBody } from "@/backend";
import { look, proposed } from "@/tools";
import Diff from "./Diff.vue";
import Markdown from "./Markdown.vue";
import { Button } from "./ui/button";

const props = defineProps<{ body: PermissionBody; open: boolean; folder: string; keys: boolean }>();
defineEmits<{ answer: [allow: boolean] }>();

const l = computed(() => look(props.body, props.folder));
const hunks = computed(() => props.body.patch ?? proposed(props.body));
const plan = computed(() => (props.body.name === "ExitPlanMode" ? String(props.body.input.plan ?? "") : ""));
const title = computed(() => {
  if (plan.value) return "Go ahead with this plan?";
  if (props.body.name === "Bash") return "Run this command?";
  if (props.body.name === "Edit") return `Edit ${l.value.what}?`;
  if (props.body.name === "Write") return `Write ${l.value.what}?`;
  if (props.body.name === "Read") return `Read ${l.value.what}?`;
  return `Allow ${l.value.done}?`;
});
const exact = computed(() =>
  props.body.name === "Bash" ? String(props.body.input.command) : JSON.stringify(props.body.input, null, 2),
);
/** Options that change what gets approved. */
const extra = computed(() => {
  const { command, description, timeout, ...bash } = props.body.input;
  const rest = props.body.name === "Bash" ? bash : hunks.value ? { replace_all: props.body.input.replace_all } : {};
  return Object.entries(rest).filter(([, v]) => v).map(([k, v]) => `${k}: ${JSON.stringify(v)}`).join(", ");
});
</script>

<template>
  <section
    v-if="open"
    class="flex flex-col gap-2 rounded-lg bg-wait-bg p-3 inset-ring inset-ring-wait-line text-[13px]"
    aria-label="Permission request"
  >
    <h3 class="flex items-center gap-2"><ShieldAlert class="size-4 shrink-0 text-wait" /><span class="min-w-0 truncate">{{ title }}</span></h3>
    <Markdown v-if="plan" :text="plan" class="scroll max-h-80 rounded-[6px] bg-background px-3 py-2" />
    <Diff v-else-if="hunks" :hunks="hunks" :path="l.what" class="max-h-80 rounded-[6px] bg-background" />
    <pre v-else class="scroll max-h-80 cursor-auto rounded-[6px] bg-background px-2 py-1 font-mono text-[12.5px] leading-[1.6] whitespace-pre-wrap select-text [overflow-wrap:anywhere]">{{ exact }}</pre>
    <p v-if="extra" class="font-mono text-xs text-muted-foreground">{{ extra }}</p>
    <p v-if="body.why && !hunks && !plan" class="text-muted-foreground">{{ body.why }}</p>
    <div class="flex gap-2">
      <Button @click="$emit('answer', true)">Approve <kbd v-if="keys" class="font-sans text-[11px] opacity-[.72]">⌥A</kbd></Button>
      <Button variant="outline" @click="$emit('answer', false)">Deny <kbd v-if="keys" class="font-sans text-[11px] opacity-[.72]">⌥D</kbd></Button>
    </div>
  </section>
  <div v-else class="tool flex h-8 items-center gap-2 px-2 text-[13px] text-muted-foreground">
    <Check v-if="body.allowed" class="size-3.5 shrink-0" /><X v-else class="size-3.5 shrink-0" />
    <span class="shrink-0">{{ body.allowed === undefined ? "Not answered" : body.allowed ? "Approved" : "Denied" }}</span>
    <code class="min-w-0 truncate font-mono text-xs">{{ plan ? "plan" : l.what }}</code>
  </div>
</template>
