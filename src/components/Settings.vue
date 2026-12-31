<script setup lang="ts">
import { getVersion } from "@tauri-apps/api/app";
import { LoaderCircle, RefreshCw } from "@lucide/vue";
import { computed, ref } from "vue";
import logo from "../../designs/logo.svg";
import { checking, checkProviders, choices, providers, settings, short, type Pick, type Provider } from "@/backend";
import { startWith } from "@/start";
import { prefs } from "@/prefs";
import ModelPicker from "./ModelPicker.vue";
import ProviderIcon from "./ProviderIcon.vue";
import Segments from "./Segments.vue";
import { Button } from "./ui/button";

const version = ref("");
getVersion().then((v) => (version.value = v));

const start = computed<Pick | undefined>({ get: startWith, set: (v) => (prefs.start = v ?? null) });
const problem = ref("");
const check = () => checkProviders().then(() => (problem.value = ""), (e) => (problem.value = String(e)));
function toggle(id: Provider, on: boolean) {
  prefs.off = on ? prefs.off.filter((p) => p !== id) : [...prefs.off, id];
}
const count = (id: Provider) => choices.value.filter((c) => c.provider === id).length;
const row = "flex min-h-7 items-center gap-2 border-t py-3 [&_h3]:text-sm [&_h3+p]:mt-0.5";
</script>

<template>
  <section class="flex min-w-0 flex-1 flex-col">
    <div class="h-11 shrink-0" data-tauri-drag-region />
    <div class="scroll flex-1 px-8 pb-12">
      <div class="mx-auto max-w-180">
        <header class="mb-4 flex min-h-7 items-center justify-between">
          <h1 class="text-xl tracking-[-.01em] capitalize">{{ settings }}</h1>
          <Button v-if="settings === 'providers'" variant="outline" :disabled="checking" @click="check">
            <LoaderCircle v-if="checking" class="size-3.5 animate-spin" /><RefreshCw v-else class="size-3.5" />Check again
          </Button>
        </header>

        <template v-if="settings === 'appearance'">
          <div :class="row"><h3 class="flex-1">Theme</h3><Segments v-model="prefs.theme" label="Theme" :options="[['light', 'Light'], ['dark', 'Dark'], ['system', 'System']]" /></div>
          <div :class="row"><h3 class="flex-1">Message size</h3><Segments v-model="prefs.size" label="Message size" :options="[[13, '13'], [14, '14'], [16, '16']]" /></div>
          <div :class="row">
            <div class="flex-1"><h3>Thread list</h3><p class="text-xs text-muted-foreground">Comfortable puts the folder on its own line.</p></div>
            <Segments v-model="prefs.density" label="Thread list" :options="[['compact', 'Compact'], ['comfortable', 'Comfortable']]" />
          </div>
        </template>

        <div v-else-if="settings === 'general'" :class="row">
          <div class="flex-1">
            <h3>Default CLI and model</h3>
            <p class="text-xs text-muted-foreground">{{ prefs.start ? "New threads start with this model." : "New threads start with the last model you used." }}</p>
          </div>
          <Button v-if="prefs.start" variant="ghost" @click="prefs.start = null">Use the last one</Button>
          <span class="min-w-0 rounded-md inset-ring inset-ring-input [&>button]:text-foreground"><ModelPicker v-model="start" /></span>
        </div>

        <template v-else-if="settings === 'providers'">
          <p v-if="problem" role="alert" class="pb-3 text-destructive">{{ problem }}</p>
          <p v-if="!providers.length" class="border-t py-4 text-muted-foreground">Looking for the CLIs on this Mac…</p>
          <div v-for="p in providers" :key="p.id" :class="row" class="py-4!">
            <ProviderIcon :provider="p.id" class="size-4" />
            <div class="ml-1 min-w-0 flex-1 select-text">
              <h3>{{ p.name }} <span class="text-xs font-normal text-muted-foreground tabular-nums">{{ p.version }}</span></h3>
              <p v-if="p.problem" class="text-xs text-destructive">{{ p.problem }}</p>
              <p v-else class="truncate text-xs text-muted-foreground">{{ prefs.off.includes(p.id) ? "Off" : count(p.id) === 1 ? "1 model" : `${count(p.id)} models` }}</p>
            </div>
            <code v-if="p.path" class="min-w-0 truncate font-mono text-xs text-muted-foreground select-text">{{ short(p.path) }}</code>
            <input
              type="checkbox"
              class="switch ml-2"
              :aria-label="`Use ${p.name}`"
              :checked="!prefs.off.includes(p.id)"
              @change="toggle(p.id, ($event.target as HTMLInputElement).checked)"
            />
          </div>
        </template>

        <template v-else>
          <div :class="row" class="py-4!">
            <img :src="logo" alt="" class="size-16" />
            <div><h3>casper</h3><p class="text-xs text-muted-foreground">Coding agents on your own machines</p></div>
          </div>
          <div :class="row"><h3 class="flex-1">Version</h3><span class="text-muted-foreground tabular-nums select-text">{{ version }}</span></div>
        </template>
      </div>
    </div>
  </section>
</template>
