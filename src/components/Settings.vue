<script setup lang="ts">
import { getVersion } from "@tauri-apps/api/app";
import { Check, LoaderCircle, PanelLeftOpen, Plus, RefreshCw, Trash2 } from "@lucide/vue";
import { computed, reactive, ref, useTemplateRef, watch } from "vue";
import logo from "../../designs/logo.svg";
import {
  addMachine,
  checking,
  checkingMachines,
  checkMachines,
  checkProviders,
  choices,
  deleteMachine,
  installCli,
  integrations,
  loadIntegrations,
  localMachine,
  machines,
  previewCapabilities,
  providers,
  saveIntegration,
  settings,
  short,
  testIntegration,
  updateMachine,
  type MachineIconName,
  type MachineStatus,
  type Pick,
  type PreviewCapabilities,
  type Provider,
} from "@/backend";
import { startWith } from "@/start";
import { prefs } from "@/prefs";
import MachineIcon from "./MachineIcon.vue";
import MachinePicker from "./MachinePicker.vue";
import ModelPicker from "./ModelPicker.vue";
import ProviderIcon from "./ProviderIcon.vue";
import Segments from "./Segments.vue";
import { Button } from "./ui/button";

const version = ref("");
getVersion().then((v) => (version.value = v));

const start = computed<Pick | undefined>({ get: startWith, set: (v) => (prefs.start = v ?? null) });
const defaultMachine = computed({
  get: () => prefs.defaultMachine ?? localMachine.value?.id ?? null,
  set: (id: number | null) => (prefs.defaultMachine = id),
});

const problem = ref("");
const check = () => checkProviders().then(() => (problem.value = ""), (e) => (problem.value = String(e)));
const refreshMachines = () => checkMachines().then(() => (problem.value = ""), (e) => (problem.value = String(e)));

function toggle(id: Provider, on: boolean) {
  prefs.off = on ? prefs.off.filter((p) => p !== id) : [...prefs.off, id];
}
const count = (id: Provider) => choices.value.filter((c) => c.provider === id).length;
const row = "flex min-h-7 items-center gap-2 border-t py-3 [&_h3]:text-sm [&_h3+p]:mt-0.5";

// ---- Machines ----
const ALL_CLIS: { id: Provider; name: string }[] = [
  { id: "claude", name: "Claude Code" },
  { id: "opencode", name: "OpenCode" },
  { id: "antigravity", name: "Antigravity" },
];
const ICON_TYPES: { id: MachineIconName; label: string }[] = [
  { id: "mac-mini", label: "Mac mini" },
  { id: "macbook", label: "MacBook" },
  { id: "server", label: "Linux server" },
  { id: "android", label: "Android" },
  { id: "node", label: "Other" },
];

const installing = reactive<Record<string, boolean>>({});
const confirming = ref<number | null>(null);

const installed = (m: MachineStatus, p: Provider) => {
  const info = m.providers.find((x) => x.id === p);
  return !!info && !!info.path;
};

async function doInstall(m: MachineStatus, p: Provider) {
  const key = `${m.id}:${p}`;
  if (installing[key]) return;
  installing[key] = true;
  problem.value = "";
  try {
    await installCli(m.id, p);
  } catch (e) {
    problem.value = String(e);
  } finally {
    installing[key] = false;
  }
}

async function doRemove(id: number) {
  if (confirming.value !== id) {
    confirming.value = id;
    return;
  }
  confirming.value = null;
  problem.value = "";
  try {
    await deleteMachine(id);
    if (prefs.defaultMachine === id) prefs.defaultMachine = null;
  } catch (e) {
    problem.value = String(e);
  }
}

function stats(m: MachineStatus) {
  if (!m.online) {
    if (m.error) return m.error;
    if (m.last_seen) {
      const mins = Math.max(1, Math.round((Date.now() / 1000 - m.last_seen) / 60));
      return mins < 60 ? `Offline, last seen ${mins}m ago` : `Offline, last seen ${Math.round(mins / 60)}h ago`;
    }
    return "Offline";
  }
  const parts: string[] = [];
  if (m.cpu) parts.push(`CPU ${m.cpu}`);
  if (m.ram) parts.push(`RAM ${m.ram}`);
  parts.push(`${m.active_agents} ${m.active_agents === 1 ? "active" : "active"}`);
  return parts.join(" · ");
}

// ---- Add / Edit Machine Dialog ----
const dialog = useTemplateRef("dialog");
const saving = ref(false);
const formError = ref("");
const form = reactive({
  id: null as number | null,
  is_local: false,
  name: "",
  host: "",
  user: "",
  port: "",
  icon: "" as MachineIconName,
});

function openAdd() {
  Object.assign(form, { id: null, is_local: false, name: "", host: "", user: "", port: "", icon: "" });
  formError.value = "";
  dialog.value?.showModal();
}

function openEdit(m: MachineStatus) {
  Object.assign(form, {
    id: m.id,
    is_local: m.is_local,
    name: m.name,
    host: m.host,
    user: m.user,
    port: m.port ? String(m.port) : "",
    icon: (m.icon || "") as MachineIconName,
  });
  formError.value = "";
  dialog.value?.showModal();
}

function closeDialog() {
  dialog.value?.close();
}

async function saveMachine() {
  if (saving.value) return;
  const port = form.port.trim() ? Number(form.port.trim()) : null;
  if (port !== null && (!Number.isInteger(port) || port < 1 || port > 65535)) {
    formError.value = "Port must be between 1 and 65535.";
    return;
  }
  saving.value = true;
  formError.value = "";
  try {
    const payload = {
      name: form.name.trim() || form.host.trim().split(".")[0] || "machine",
      host: form.host.trim(),
      user: form.user.trim(),
      port,
      icon: form.icon,
    };
    if (form.id !== null) {
      await updateMachine({ id: form.id, ...payload });
    } else {
      await addMachine(payload);
    }
    closeDialog();
  } catch (e) {
    formError.value = String(e);
  } finally {
    saving.value = false;
  }
}

// ---- Integrations ----
const intDrafts = reactive<Record<string, { enabled: boolean; url: string; user: string; secret: string }>>({});
const intStatus = reactive<Record<string, { ok?: string; err?: string; busy?: boolean }>>({});

function syncIntegrations() {
  for (const item of integrations.value) {
    intDrafts[item.id] = {
      enabled: item.enabled,
      url: item.url,
      user: item.user,
      secret: "",
    };
  }
}

const previewCaps = ref<PreviewCapabilities>({ web: true, android: false, desktop: false });

watch(
  settings,
  async (tab) => {
    if (tab === "integrations") {
      await loadIntegrations().catch((e) => (problem.value = String(e)));
      syncIntegrations();
    } else if (tab === "general") {
      previewCaps.value = await previewCapabilities().catch(() => previewCaps.value);
    }
  },
  { immediate: true },
);

async function doSaveIntegration(id: string) {
  const d = intDrafts[id];
  if (!d) return;
  intStatus[id] = { busy: true };
  try {
    await saveIntegration({
      id,
      enabled: d.enabled,
      url: d.url,
      user: d.user,
      secret: d.secret.trim() ? d.secret.trim() : undefined,
    });
    d.secret = "";
    intStatus[id] = { ok: "Saved." };
  } catch (e) {
    intStatus[id] = { err: String(e) };
  }
}

async function doTestIntegration(id: string) {
  await doSaveIntegration(id);
  if (intStatus[id]?.err) return;
  intStatus[id] = { busy: true };
  try {
    const msg = await testIntegration(id);
    intStatus[id] = { ok: msg };
  } catch (e) {
    intStatus[id] = { err: String(e) };
  }
}
</script>

<template>
  <section class="flex min-w-0 flex-1 flex-col">
    <div class="flex h-11 shrink-0 items-center" :class="prefs.sidebar ? 'px-4' : 'pl-20'" data-tauri-drag-region>
      <button
        v-if="!prefs.sidebar"
        type="button"
        class="grid size-7 shrink-0 place-items-center rounded-md text-faint hover:bg-accent hover:text-foreground"
        aria-label="Show sidebar"
        title="Show sidebar (⌘B)"
        @click="prefs.sidebar = true"
      >
        <PanelLeftOpen class="size-4" />
      </button>
    </div>
    <div class="scroll flex-1 px-8 pb-12">
      <div class="mx-auto max-w-180">
        <header class="mb-4 flex min-h-7 items-center justify-between gap-2">
          <h1 class="text-xl tracking-[-.01em] capitalize">{{ settings }}</h1>
          <div v-if="settings === 'machines'" class="flex items-center gap-2">
            <Button variant="ghost" size="sm" :disabled="checkingMachines" aria-label="Refresh machines" @click="refreshMachines">
              <LoaderCircle v-if="checkingMachines" class="size-3.5 animate-spin" /><RefreshCw v-else class="size-3.5" />
            </Button>
            <Button variant="outline" size="sm" @click="openAdd"><Plus class="size-3.5" />Add Machine</Button>
          </div>
          <Button v-else-if="settings === 'providers'" variant="outline" :disabled="checking" @click="check">
            <LoaderCircle v-if="checking" class="size-3.5 animate-spin" /><RefreshCw v-else class="size-3.5" />Check again
          </Button>
        </header>

        <template v-if="settings === 'appearance'">
          <div :class="row"><h3 class="flex-1">Theme</h3><Segments v-model="prefs.theme" label="Theme" :options="[['light', 'Light'], ['dark', 'Dark'], ['system', 'System']]" /></div>
          <div :class="row"><h3 class="flex-1">Message size</h3><Segments v-model="prefs.size" label="Message size" :options="[[13, '13'], [14, '14'], [16, '16']]" /></div>
          <div :class="row">
            <div class="flex-1"><h3>Thread list</h3><p class="text-xs text-muted-foreground">Comfortable puts the machine and folder on their own line.</p></div>
            <Segments v-model="prefs.density" label="Thread list" :options="[['compact', 'Compact'], ['comfortable', 'Comfortable']]" />
          </div>
        </template>

        <template v-else-if="settings === 'general'">
          <div :class="row">
            <div class="flex-1">
              <h3>Default machine</h3>
              <p class="text-xs text-muted-foreground">New threads start on this machine.</p>
            </div>
            <span class="min-w-0 rounded-md inset-ring inset-ring-input [&>button]:text-foreground"><MachinePicker v-model="defaultMachine" /></span>
          </div>
          <div :class="row">
            <div class="flex-1">
              <h3>Default CLI and model</h3>
              <p class="text-xs text-muted-foreground">{{ prefs.start ? "New threads start with this model." : "New threads start with the last model you used." }}</p>
            </div>
            <Button v-if="prefs.start" variant="ghost" @click="prefs.start = null">Use the last one</Button>
            <span class="min-w-0 rounded-md inset-ring inset-ring-input [&>button]:text-foreground"><ModelPicker v-model="start" :machine-id="defaultMachine" /></span>
          </div>
          <h2 class="mt-8 mb-3 text-sm">Live Preview</h2>
          <div :class="row">
            <h3 class="flex-1">Open when a dev server starts</h3>
            <input v-model="prefs.autoPreview" type="checkbox" class="switch" aria-label="Open preview when a dev server starts" />
          </div>
          <div :class="row">
            <div class="flex-1"><h3>Web apps</h3><p class="text-xs text-muted-foreground">Localhost and SSH port forward over Tailscale</p></div>
            <span class="inline-flex items-center gap-1.5 text-xs text-muted-foreground"><span class="size-[7px] rounded-full bg-ok" />Ready</span>
          </div>
          <div :class="row">
            <div class="flex-1"><h3>Android apps</h3><p class="text-xs text-muted-foreground">scrcpy</p></div>
            <span v-if="previewCaps.android" class="inline-flex items-center gap-1.5 text-xs text-muted-foreground"><span class="size-[7px] rounded-full bg-ok" />Ready</span>
            <span v-else class="text-xs text-faint">Install scrcpy + adb</span>
          </div>
          <div :class="row">
            <div class="flex-1"><h3>Desktop apps</h3><p class="text-xs text-muted-foreground">noVNC / websockify</p></div>
            <span v-if="previewCaps.desktop" class="inline-flex items-center gap-1.5 text-xs text-muted-foreground"><span class="size-[7px] rounded-full bg-ok" />Ready</span>
            <span v-else class="text-xs text-faint">Install websockify</span>
          </div>
        </template>

        <template v-else-if="settings === 'machines'">
          <p v-if="problem" role="alert" class="pb-3 text-destructive">{{ problem }}</p>
          <p v-if="!machines.length" class="border-t py-4 text-muted-foreground">No machines yet. Add one by its Tailscale name or IP.</p>
          <table v-else class="w-full border-collapse">
            <thead>
              <tr>
                <th class="pb-2 text-left text-xs font-normal text-muted-foreground"><span class="sr-only">Machine</span></th>
                <th v-for="c in ALL_CLIS" :key="c.id" scope="col" class="px-2 pb-2 text-center text-xs font-normal whitespace-nowrap text-muted-foreground">
                  <span class="inline-flex items-center gap-1.5"><ProviderIcon :provider="c.id" />{{ c.name }}</span>
                </th>
                <th class="pb-2 text-right text-xs font-normal text-muted-foreground"><span class="sr-only">Actions</span></th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="m in machines" :key="m.id" class="border-t" :class="{ 'opacity-70': !m.online }">
                <td class="h-16 w-[99%] py-3 pr-2 pl-0 text-left">
                  <div class="grid grid-cols-[7px_1fr] items-center gap-x-2">
                    <span
                      class="size-[7px] rounded-full"
                      :class="m.online ? 'bg-ok' : 'border border-faint'"
                      role="img"
                      :aria-label="m.online ? 'Online' : 'Offline'"
                    />
                    <h3 class="flex items-center gap-2 text-sm">
                      <MachineIcon :icon="m.icon" class="text-muted-foreground" />
                      <span>{{ m.name }}</span>
                      <span v-if="m.is_local" class="text-[11px] font-normal text-faint">this Mac</span>
                    </h3>
                    <p class="col-start-2 truncate text-xs whitespace-nowrap text-muted-foreground tabular-nums">{{ stats(m) }}</p>
                  </div>
                </td>
                <td v-for="c in ALL_CLIS" :key="c.id" class="h-16 px-2 py-3 text-center">
                  <LoaderCircle v-if="installing[`${m.id}:${c.id}`]" class="mx-auto size-4 animate-spin text-muted-foreground" aria-label="Installing" />
                  <Check v-else-if="installed(m, c.id)" class="mx-auto size-4" :class="m.online ? 'text-ok' : 'text-faint'" aria-label="Installed" />
                  <Button v-else-if="m.online" variant="outline" size="sm" class="h-6.5 px-2.5 text-xs" @click="doInstall(m, c.id)">Install</Button>
                  <span v-else class="text-muted-foreground" aria-label="Not installed">–</span>
                </td>
                <td class="h-16 py-3 pr-0 pl-2 text-right">
                  <div class="flex items-center justify-end gap-1">
                    <Button variant="ghost" size="sm" @click="openEdit(m)">Edit</Button>
                    <Button
                      v-if="!m.is_local"
                      variant="ghost"
                      size="sm"
                      class="text-destructive hover:bg-del hover:text-destructive"
                      :class="{ 'bg-del': confirming === m.id }"
                      @click="doRemove(m.id)"
                      @blur="confirming = null"
                    >
                      <Trash2 class="size-3.5" />{{ confirming === m.id ? "Confirm" : "Remove" }}
                    </Button>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </template>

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

        <template v-else-if="settings === 'integrations'">
          <p class="pb-3 text-xs text-muted-foreground">
            casper runs a local loopback MCP server shared by all CLIs (and tunneled over SSH to remote machines). Keys stay in your Keychain.
          </p>
          <div v-for="item in integrations" :key="item.id" class="border-t py-4">
            <div class="flex items-start justify-between gap-3">
              <div class="min-w-0 flex-1">
                <h3 class="text-sm">{{ item.name }}</h3>
                <p class="mt-0.5 text-xs text-muted-foreground">{{ item.description }}</p>
              </div>
              <input
                v-if="intDrafts[item.id]"
                v-model="intDrafts[item.id].enabled"
                type="checkbox"
                class="switch mt-0.5"
                :aria-label="`Enable ${item.name}`"
                @change="doSaveIntegration(item.id)"
              />
            </div>
            <div v-if="intDrafts[item.id]" class="mt-3 grid gap-2.5 sm:grid-cols-2">
              <label class="flex flex-col gap-1 text-xs text-muted-foreground sm:col-span-2">
                Address
                <input
                  v-model="intDrafts[item.id].url"
                  :placeholder="item.id === 'backrest' ? 'http://100.x.y.z:9898' : 'http://100.x.y.z:2283'"
                  spellcheck="false"
                  class="h-8 rounded-md px-3 font-mono text-xs text-foreground inset-ring inset-ring-input focus:inset-ring-faint"
                />
              </label>
              <label v-if="item.id === 'backrest'" class="flex flex-col gap-1 text-xs text-muted-foreground">
                Username (optional)
                <input
                  v-model="intDrafts[item.id].user"
                  placeholder="admin"
                  spellcheck="false"
                  class="h-8 rounded-md px-3 font-mono text-xs text-foreground inset-ring inset-ring-input focus:inset-ring-faint"
                />
              </label>
              <label
                class="flex flex-col gap-1 text-xs text-muted-foreground"
                :class="item.id === 'immich' ? 'sm:col-span-2' : ''"
              >
                {{ item.id === "backrest" ? "Password (optional)" : "API key" }}
                <input
                  v-model="intDrafts[item.id].secret"
                  type="password"
                  :placeholder="item.has_secret ? 'Saved in Keychain — leave blank to keep' : 'Enter secret'"
                  spellcheck="false"
                  class="h-8 rounded-md px-3 font-mono text-xs text-foreground inset-ring inset-ring-input focus:inset-ring-faint"
                />
              </label>
            </div>
            <div class="mt-3 flex items-center gap-2">
              <Button size="sm" variant="outline" :disabled="intStatus[item.id]?.busy" @click="doSaveIntegration(item.id)">Save</Button>
              <Button size="sm" variant="ghost" :disabled="intStatus[item.id]?.busy" @click="doTestIntegration(item.id)">
                <LoaderCircle v-if="intStatus[item.id]?.busy" class="size-3.5 animate-spin" />
                Test connection
              </Button>
              <span v-if="intStatus[item.id]?.ok" class="text-xs text-ok">{{ intStatus[item.id]?.ok }}</span>
              <span v-else-if="intStatus[item.id]?.err" class="text-xs text-destructive">{{ intStatus[item.id]?.err }}</span>
            </div>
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

    <dialog
      ref="dialog"
      class="m-auto w-96 rounded-2xl border-0 bg-popover p-6 text-popover-foreground shadow-xl ring-1 ring-border backdrop:bg-black/40"
    >
      <form class="flex flex-col gap-4" @submit.prevent="saveMachine">
        <h2 class="text-base">{{ form.id !== null ? "Edit machine" : "Add machine" }}</h2>
        <label class="flex flex-col gap-1 text-xs text-muted-foreground">
          Name
          <input
            v-model="form.name"
            required
            placeholder="linux-dev"
            spellcheck="false"
            class="h-8 rounded-md px-3 text-[13px] text-foreground inset-ring inset-ring-input focus:inset-ring-faint"
          />
        </label>
        <label v-if="!form.is_local" class="flex flex-col gap-1 text-xs text-muted-foreground">
          Tailscale host or IP
          <input
            v-model="form.host"
            required
            placeholder="linux-dev.tail1234.ts.net or 100.x.y.z"
            spellcheck="false"
            class="h-8 rounded-md px-3 font-mono text-xs text-foreground inset-ring inset-ring-input focus:inset-ring-faint"
          />
        </label>
        <div v-if="!form.is_local" class="grid grid-cols-[1fr_92px] gap-2">
          <label class="flex flex-col gap-1 text-xs text-muted-foreground">
            SSH user
            <input
              v-model="form.user"
              placeholder="dev"
              spellcheck="false"
              class="h-8 rounded-md px-3 font-mono text-xs text-foreground inset-ring inset-ring-input focus:inset-ring-faint"
            />
          </label>
          <label class="flex flex-col gap-1 text-xs text-muted-foreground">
            Port
            <input
              v-model="form.port"
              placeholder="22"
              inputmode="numeric"
              class="h-8 rounded-md px-3 font-mono text-xs text-foreground inset-ring inset-ring-input focus:inset-ring-faint"
            />
          </label>
        </div>
        <fieldset class="border-0 p-0 text-xs text-muted-foreground">
          <legend class="pb-1">Icon</legend>
          <div class="grid grid-cols-5 gap-1">
            <label
              v-for="t in ICON_TYPES"
              :key="t.id"
              class="relative flex cursor-pointer flex-col items-center gap-1 rounded-lg border py-2 text-center text-[11px] leading-tight transition-colors hover:bg-accent"
              :class="form.icon === t.id ? 'border-faint bg-active text-foreground' : 'border-transparent'"
            >
              <input v-model="form.icon" type="radio" :value="t.id" class="sr-only" />
              <MachineIcon :icon="t.id" class="size-5!" />
              <span>{{ t.label }}</span>
            </label>
          </div>
          <p v-if="form.id === null" class="mt-2 text-[11px] text-faint">Leave unselected and casper picks one when it connects.</p>
        </fieldset>
        <p v-if="formError" role="alert" class="text-xs text-destructive">{{ formError }}</p>
        <div class="flex justify-end gap-2 pt-1">
          <Button type="button" variant="ghost" @click="closeDialog">Cancel</Button>
          <Button type="submit" :disabled="saving">
            <LoaderCircle v-if="saving" class="size-3.5 animate-spin" />
            {{ form.id !== null ? "Save" : "Connect" }}
          </Button>
        </div>
      </form>
    </dialog>
  </section>
</template>
