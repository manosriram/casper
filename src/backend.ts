// The Rust backend, and the state the UI keeps of it.
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { computed, reactive, ref } from "vue";
import { prefs, stored } from "./prefs";

export type Status = "permission" | "working" | "idle";
export type Provider = "claude" | "opencode" | "antigravity";
export type MachineIconName = "mac-mini" | "macbook" | "server" | "android" | "node" | "";
export type Machine = {
  id: number;
  name: string;
  host: string;
  user: string;
  port: number | null;
  icon: MachineIconName;
  is_local: boolean;
  last_seen: number | null;
};
export type MachineStatus = Machine & {
  online: boolean;
  cpu: string | null;
  ram: string | null;
  active_agents: number;
  providers: ProviderInfo[];
  error: string | null;
};
export type IntegrationInfo = {
  id: string;
  name: string;
  description: string;
  enabled: boolean;
  url: string;
  user: string;
  has_secret: boolean;
};
export type PreviewTarget = {
  url: string;
  display: string;
  port: number;
  forwarded: boolean;
};
export type PreviewCapabilities = {
  web: boolean;
  android: boolean;
  desktop: boolean;
};
export type Thread = {
  id: number;
  title: string;
  folder: string;
  provider: Provider;
  model: string;
  machine_id: number;
  status: Status;
  /** The thread this one was handed over from. */
  parent: number | null;
  /** What a linked thread said last. */
  last: string | null;
};
export type ProviderInfo = {
  id: Provider;
  name: string;
  path: string | null;
  version: string | null;
  models: { id: string; name: string; alias?: string | null }[];
  problem: string | null;
};
/** A model that can be used now. `handle` is what `@` calls it, `alias` a short name its CLI has for it. */
export type Choice = {
  provider: Provider;
  model: string;
  name: string;
  handle: string;
  alias?: string | null;
  machine_id?: number;
  machine_name?: string;
};
export type Hunk = { path?: string; oldStart?: number; newStart?: number; lines: string[] };
export type ToolBody = {
  tool_id: string;
  name: string;
  input: Record<string, any>;
  output?: string;
  patch?: Hunk[] | null;
  failed?: boolean;
};
export type PermissionBody = ToolBody & { why: string; allowed?: boolean };
type Of<K, B> = { id: number; kind: K; open: boolean; body: B };
export type Item =
  | Of<"user", { text: string }>
  | Of<"text", { text: string }>
  | Of<"note", { text: string; error?: boolean }>
  | Of<"handoff", { text: string; thread: number; asked?: boolean }>
  | Of<"tool", ToolBody>
  | Of<"permission", PermissionBody>;
type Update =
  | { type: "items"; items: Item[] }
  | { type: "item"; item: Item }
  | { type: "text"; id: number; delta: string };

export const threads = ref<Thread[]>([]);
/** The open thread's id, or `null` on New Thread. */
export const current = ref<number | null>(null);
export const thread = computed(() => threads.value.find((t) => t.id === current.value));
export const items = ref<Item[]>([]);
/** The open page of Settings, if any. */
export const settings = ref<"appearance" | "general" | "machines" | "providers" | "integrations" | "about" | null>(null);

export const integrations = ref<IntegrationInfo[]>([]);
export async function loadIntegrations() {
  integrations.value = await invoke<IntegrationInfo[]>("list_integrations");
}
export async function saveIntegration(input: {
  id: string;
  enabled: boolean;
  url: string;
  user: string;
  secret?: string;
}) {
  const updated = await invoke<IntegrationInfo>("save_integration", {
    id: input.id,
    enabled: input.enabled,
    url: input.url,
    user: input.user,
    secret: input.secret ?? null,
  });
  const i = integrations.value.findIndex((x) => x.id === updated.id);
  if (i >= 0) integrations.value[i] = updated;
  else integrations.value.push(updated);
  return updated;
}
export const testIntegration = (id: string) => invoke<string>("test_integration", { id });

export const openPreview = (machineId: number | null | undefined, port: number, path = "") =>
  invoke<PreviewTarget>("open_preview", { machineId: machineId ?? null, port, path });
export const detectPorts = (machineId?: number | null) =>
  invoke<number[]>("detect_ports", { machineId: machineId ?? null });
export const previewCapabilities = () => invoke<PreviewCapabilities>("preview_capabilities");

export const machines = ref<MachineStatus[]>(stored("machines", []));
export const checkingMachines = ref(false);

export const localMachine = computed(() => machines.value.find((m) => m.is_local) ?? machines.value[0]);
export const machineById = (id?: number | null) =>
  machines.value.find((m) => m.id === id) ?? localMachine.value;

/** What the CLIs offer. Asking takes seconds, so the last answer shows until there's a new one. */
export const providers = ref<ProviderInfo[]>(stored("providers", []));
export const checking = ref(false);
export async function checkProviders() {
  if (checking.value) return;
  checking.value = true;
  try {
    providers.value = await invoke<ProviderInfo[]>("providers");
    localStorage.setItem("providers", JSON.stringify(providers.value));
  } finally {
    checking.value = false;
  }
}

export async function checkMachines() {
  if (checkingMachines.value) return;
  checkingMachines.value = true;
  try {
    if (!machines.value.length) {
      const bare = await invoke<Machine[]>("list_machines");
      machines.value = bare.map((m) => ({
        ...m,
        online: m.is_local,
        cpu: null,
        ram: null,
        active_agents: 0,
        providers: m.is_local ? providers.value : [],
        error: null,
      }));
    }
    const probed = await invoke<MachineStatus[]>("probe_machines");
    machines.value = probed;
    localStorage.setItem("machines", JSON.stringify(probed));
    const local = probed.find((m) => m.is_local);
    if (local?.providers.length) {
      providers.value = local.providers;
      localStorage.setItem("providers", JSON.stringify(local.providers));
    }
  } finally {
    checkingMachines.value = false;
  }
}

export function providersFor(machineId?: number | null): ProviderInfo[] {
  const m = machineById(machineId);
  if (m && m.providers.length) return m.providers;
  return providers.value;
}

export function choicesFrom(list: ProviderInfo[]): Choice[] {
  const all = list
    .filter((p) => !p.problem && !prefs.off.includes(p.id))
    .flatMap((p) => p.models.map((m) => ({ provider: p.id, model: m.id, name: m.name, alias: m.alias })));
  // `claude-opus-5-6` -> `opus-5-6`, `gemini-4-neon-medium` -> `neon-medium`.
  const taken = new Set<string | null | undefined>(all.map((c) => c.alias));
  return all.map((c) => {
    const id = c.model.toLowerCase().replace(/[^\w./:-]+/g, "-").replace(/\W+$/, "");
    const brief = id
      .split("/")
      .pop()!
      .replace(/^(?:claude|gemini(?:-\d+(?:\.\d+)?|-pro)?)-/, "")
      .replace(/-\d{8}$/, "");
    const handle = [brief, id].find((h) => !taken.has(h)) ?? `${c.provider}/${id}`;
    taken.add(handle);
    return { ...c, handle };
  });
}

export const choices = computed<Choice[]>(() => choicesFrom(providers.value));
export const choicesFor = (machineId?: number | null) => choicesFrom(providersFor(machineId));
export const nameOf = (provider: Provider, model: string) =>
  providers.value.find((p) => p.id === provider)?.models.find((m) => m.id === model || m.alias === model)?.name ?? model.split("/").pop()!;

/** Unsent text, by thread id (`new` for New Thread). */
export const drafts = reactive<Record<string, string>>({});

function put(t: Thread) {
  const i = threads.value.findIndex((x) => x.id === t.id);
  const starts = i >= 0 && threads.value[i].status === "idle" && t.status !== "idle";
  if (i >= 0 && !starts) threads.value[i] = t;
  else {
    if (i >= 0) threads.value.splice(i, 1);
    threads.value.unshift(t);
  }
}

export async function load() {
  await listen<Thread>("thread", (e) => put(e.payload));
  threads.value = await invoke<Thread[]>("threads");
  checkMachines().catch(console.error);
}

let channel: Channel<Update> | undefined;

export async function open(id: number | null) {
  settings.value = null;
  if (id === current.value && id !== null) return;
  current.value = id;
  items.value = [];
  channel = undefined;
  if (id === null) return;

  const c = new Channel<Update>();
  channel = c;
  // Text arrives in many small pieces; drawing them once per frame is enough.
  let waiting = new Map<number, string>();
  const flush = () => {
    if (channel !== c) return;
    for (const [id, text] of waiting) {
      const item = items.value.findLast((i) => i.id === id);
      if (item?.kind === "text") item.body.text += text;
    }
    waiting = new Map();
  };
  c.onmessage = (u) => {
    if (channel !== c) return;
    if (u.type === "text") {
      if (!waiting.size) requestAnimationFrame(flush);
      waiting.set(u.id, (waiting.get(u.id) ?? "") + u.delta);
    } else if (u.type === "items") items.value = u.items;
    else {
      waiting.delete(u.item.id); // the item has all of its text
      const i = items.value.findLastIndex((x) => x.id === u.item.id);
      if (i >= 0) items.value[i] = u.item;
      else items.value.push(u.item);
    }
  };
  await invoke("open_thread", { id, updates: c });
}

export type Pick = { provider: Provider; model: string };

export async function create(
  folder: string,
  { provider, model }: Pick,
  text: string,
  then: Choice[],
  machineId?: number | null,
) {
  const t = await invoke<Thread>("create_thread", { folder, provider, model, text, then, machineId: machineId ?? null });
  if (!threads.value.some((x) => x.id === t.id)) put(t);
  return t.id;
}
/** Opens a linked thread with the first model. Each of the others takes over when the one before is done. */
export const handOver = (from: number, to: Choice[], text: string) => invoke("hand_over", { from, to, text });
export const send = (id: number, text: string, then: Choice[]) => invoke("send", { id, text, then });
export const answer = (id: number, item: number, allow: boolean) => invoke("answer", { id, item, allow });
export const stop = (id: number) => invoke("stop", { id });
export const setModel = (id: number, model: string) => invoke("set_model", { id, model });
export const completeFolder = (prefix: string, machineId?: number | null) =>
  invoke<string[]>("complete_folder", { prefix, machineId: machineId ?? null });

export async function renameThread(id: number, title: string) {
  const t = await invoke<Thread>("rename_thread", { id, title });
  put(t);
}
export async function deleteThread(id: number) {
  await invoke("delete_thread", { id });
  threads.value = threads.value.filter((t) => t.id !== id);
  if (current.value === id) open(null);
}

function upsertMachine(m: MachineStatus) {
  const i = machines.value.findIndex((x) => x.id === m.id);
  if (i >= 0) machines.value[i] = m;
  else machines.value.push(m);
  localStorage.setItem("machines", JSON.stringify(machines.value));
}

export async function addMachine(input: { name: string; host: string; user: string; port: number | null; icon: string }) {
  const m = await invoke<Machine>("add_machine", input);
  upsertMachine({ ...m, online: false, cpu: null, ram: null, active_agents: 0, providers: [], error: "Connecting…" });
  const probed = await invoke<MachineStatus>("probe_machine", { id: m.id });
  upsertMachine(probed);
  return probed;
}
export async function updateMachine(input: { id: number; name: string; host: string; user: string; port: number | null; icon: string }) {
  const m = await invoke<Machine>("update_machine", input);
  const prev = machines.value.find((x) => x.id === m.id);
  upsertMachine({
    ...(prev ?? { online: m.is_local, cpu: null, ram: null, active_agents: 0, providers: [], error: null }),
    ...m,
  });
  const probed = await invoke<MachineStatus>("probe_machine", { id: m.id });
  upsertMachine(probed);
  return probed;
}
export async function deleteMachine(id: number) {
  await invoke("delete_machine", { id });
  machines.value = machines.value.filter((m) => m.id !== id);
  localStorage.setItem("machines", JSON.stringify(machines.value));
}
export async function installCli(machineId: number, provider: Provider) {
  const probed = await invoke<MachineStatus>("install_cli", { machineId, provider });
  upsertMachine(probed);
  return probed;
}

/** `/Users/me/code/site` as `~/code/site`. */
export const short = (path: string) => path.replace(/^\/(Users|home)\/[^/]+/, "~");
export const base = (path: string) => path.split("/").filter(Boolean).pop() ?? path;
