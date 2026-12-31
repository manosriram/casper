<script setup lang="ts">
import { ChevronDown, Folder } from "@lucide/vue";
import { computed, nextTick, ref, useTemplateRef } from "vue";
import { create, open, short, threads } from "@/backend";
import Composer from "./Composer.vue";
import ModelPicker from "./ModelPicker.vue";
import { Button } from "./ui/button";

const recent = computed(() => [...new Set(threads.value.map((t) => t.folder))].slice(0, 6));
const model = ref(threads.value[0]?.model ?? "opus");
const folder = ref(recent.value[0] ?? "");
const picking = ref(false);
const typed = ref("");
const path = useTemplateRef("path");

async function toggle(on = !picking.value) {
  picking.value = on;
  typed.value = short(folder.value);
  await nextTick();
  path.value?.select();
}
function pick(f: string) {
  if (f.trim()) folder.value = f.trim();
  picking.value = false;
}
async function submit(text: string) {
  if (picking.value) pick(typed.value);
  if (!folder.value) {
    toggle(true);
    throw "Choose the folder to work in.";
  }
  const id = await create(folder.value, model.value, text);
  open(id);
}
</script>

<template>
  <section class="flex min-w-0 flex-1 flex-col">
    <div class="h-11 shrink-0" data-tauri-drag-region />
    <div class="scroll flex flex-1 flex-col items-center px-6 pb-6">
      <div class="shrink basis-[30%]" />
      <Composer draft="new" large placeholder="What should the agent do?" :submit="submit" class="max-w-160">
        <ModelPicker v-model="model" />
        <Button type="button" variant="ghost" size="sm" class="min-w-0 shrink" :aria-expanded="picking" aria-label="Folder" @click="toggle()">
          <Folder class="size-3.5" /><span class="truncate">{{ folder ? short(folder) : "Choose a folder" }}</span><ChevronDown class="size-3" />
        </Button>
        <template #panel>
          <div v-if="picking" class="border-t p-1" @keydown.esc="picking = false">
            <input
              ref="path"
              v-model="typed"
              aria-label="Folder path"
              placeholder="Type or paste a path, such as ~/code/site"
              spellcheck="false"
              autocapitalize="off"
              autocorrect="off"
              class="h-8 w-full rounded-md border border-input px-3 font-mono text-xs placeholder:text-faint focus:border-faint"
              @keydown.enter.prevent="pick(typed)"
            />
            <h3 v-if="recent.length" class="px-3 pt-2 pb-1 text-[11px] font-normal text-faint">Recent</h3>
            <button
              v-for="f in recent"
              :key="f"
              type="button"
              class="flex h-7 w-full items-center rounded-md px-3 text-left font-mono text-xs hover:bg-accent"
              @click="pick(f)"
            >
              <span class="truncate">{{ short(f) }}</span>
            </button>
          </div>
        </template>
      </Composer>
    </div>
  </section>
</template>
