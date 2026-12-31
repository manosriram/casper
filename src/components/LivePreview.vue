<script setup lang="ts">
import { openUrl } from "@tauri-apps/plugin-opener";
import { ExternalLink, Globe, LoaderCircle, RefreshCw, X } from "@lucide/vue";
import { computed, onMounted, ref, watch } from "vue";
import { detectPorts, machineById, openPreview, type PreviewTarget } from "@/backend";

const props = defineProps<{
  machineId: number;
  /** Detected port + path from agent output, if any. */
  detected?: { port: number; path: string } | null;
}>();
defineEmits<{ close: [] }>();

const host = computed(() => machineById(props.machineId));
const target = ref<PreviewTarget | null>(null);
const input = ref("");
const ports = ref<number[]>([]);
const loading = ref(false);
const error = ref("");
const frameKey = ref(0);

async function refreshPorts() {
  ports.value = await detectPorts(props.machineId).catch(() => []);
}

async function connect(port: number, path = "") {
  loading.value = true;
  error.value = "";
  try {
    target.value = await openPreview(props.machineId, port, path);
    input.value = target.value.display;
    frameKey.value++;
  } catch (e) {
    error.value = String(e);
  } finally {
    loading.value = false;
  }
}

function submitUrl() {
  const raw = input.value.trim();
  if (!raw) return;
  // Accept `5173`, `:5173/login`, `localhost:5173/app`, `http://127.0.0.1:3000/foo`, or `mac-mini:5173`
  const portOnly = raw.match(/^:?(\d{2,5})(\/.*)?$/);
  if (portOnly) {
    connect(Number(portOnly[1]), portOnly[2] ?? "");
    return;
  }
  try {
    const u = new URL(/^https?:\/\//i.test(raw) ? raw : `http://${raw}`);
    const port = Number(u.port) || (u.protocol === "https:" ? 443 : 80);
    connect(port, `${u.pathname}${u.search}${u.hash}`);
  } catch {
    error.value = "Enter a port (e.g. 5173) or URL.";
  }
}

function reload() {
  if (target.value) frameKey.value++;
  else refreshPorts();
}

function popOut() {
  if (target.value) openUrl(target.value.url).catch(console.error);
}

watch(
  () => props.detected,
  (d) => {
    if (d && (!target.value || target.value.port !== d.port)) {
      connect(d.port, d.path);
    }
  },
  { immediate: true },
);

watch(
  () => props.machineId,
  () => {
    target.value = null;
    input.value = "";
    refreshPorts();
  },
);

onMounted(async () => {
  await refreshPorts();
  if (!target.value && !props.detected && ports.value.length === 1) {
    connect(ports.value[0]);
  }
});
</script>

<template>
  <aside aria-label="Live Preview" class="flex min-w-75 flex-col bg-sidebar">
    <div class="flex h-11 shrink-0 items-center gap-1 pr-2 pl-3" data-tauri-drag-region>
      <form class="flex min-w-0 flex-1 items-center gap-2" @submit.prevent="submitUrl">
        <span
          class="size-[7px] shrink-0 rounded-full"
          :class="target ? 'bg-ok' : 'border border-faint'"
        />
        <input
          v-model="input"
          aria-label="Preview address or port"
          :placeholder="host ? `${host.name}:5173` : 'localhost:5173'"
          spellcheck="false"
          class="h-7 min-w-0 flex-1 rounded-md bg-transparent px-1.5 font-mono text-xs text-muted-foreground placeholder:text-faint hover:bg-accent focus:bg-background focus:text-foreground focus:inset-ring focus:inset-ring-input"
        />
      </form>
      <button
        type="button"
        class="grid size-7 shrink-0 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
        aria-label="Reload"
        title="Reload"
        @click="reload"
      >
        <LoaderCircle v-if="loading" class="size-3.5 animate-spin" />
        <RefreshCw v-else class="size-3.5" />
      </button>
      <button
        type="button"
        :disabled="!target"
        class="grid size-7 shrink-0 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-40"
        aria-label="Open in browser"
        title="Open in browser"
        @click="popOut"
      >
        <ExternalLink class="size-3.5" />
      </button>
      <button
        type="button"
        class="grid size-7 shrink-0 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
        aria-label="Close preview"
        title="Close preview"
        @click="$emit('close')"
      >
        <X class="size-3.5" />
      </button>
    </div>

    <div class="mx-2 mb-2 flex min-h-0 flex-1 flex-col overflow-hidden rounded-lg bg-background ring-1 ring-border">
      <p v-if="error" role="alert" class="border-b px-3 py-2 text-xs text-destructive">{{ error }}</p>
      <iframe
        v-if="target"
        :key="frameKey"
        :src="target.url"
        title="Live Preview"
        class="h-full w-full flex-1 border-0 bg-white"
      />
      <div v-else class="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center">
        <Globe class="size-6 text-faint" />
        <div>
          <p class="text-sm">No preview open</p>
          <p class="mt-0.5 text-xs text-muted-foreground">Type a port above (e.g. <code class="font-mono">5173</code>) or pick a running server.</p>
        </div>
        <div v-if="ports.length" class="flex flex-wrap justify-center gap-1.5 pt-1">
          <button
            v-for="p in ports"
            :key="p"
            type="button"
            class="inline-flex h-7 items-center gap-1.5 rounded-md bg-popover px-2.5 font-mono text-xs text-foreground ring-1 ring-input hover:bg-accent"
            @click="connect(p)"
          >
            <span class="size-1.5 rounded-full bg-ok" />:{{ p }}
          </button>
        </div>
        <button
          v-else
          type="button"
          class="text-xs text-muted-foreground underline underline-offset-2 hover:text-foreground"
          @click="refreshPorts"
        >
          Scan for dev servers
        </button>
      </div>
    </div>
  </aside>
</template>
