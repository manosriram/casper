// The Rust backend, and the state the UI keeps of it.
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { computed, reactive, ref } from "vue";
import { prefs, stored } from "./prefs";

export type Status = "permission" | "working" | "idle";
export type Provider = "claude" | "opencode" | "antigravity";
export type Thread = {
  id: number;
  title: string;
  folder: string;
  provider: Provider;
  model: string;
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
export type Choice = { provider: Provider; model: string; name: string; handle: string; alias?: string | null };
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
  | Of<"handoff", { text: string; thread: number }>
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
export const settings = ref<"appearance" | "general" | "providers" | "about" | null>(null);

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

export const choices = computed<Choice[]>(() => {
  const all = providers.value
    .filter((p) => !p.problem && !prefs.off.includes(p.id))
    .flatMap((p) => p.models.map((m) => ({ provider: p.id, model: m.id, name: m.name, alias: m.alias })));
  // `claude-opus-5-6` is `@opus-5-6`. If two CLIs have the same model, the later one keeps its full id.
  const taken = new Set<string | null | undefined>(all.map((c) => c.alias));
  return all.map((c) => {
    const id = c.model.toLowerCase().replace(/[^\w./:-]+/g, "-").replace(/\W+$/, "");
    const brief = id.split("/").pop()!.replace(/^claude-/, "").replace(/-\d{8}$/, "");
    const handle = [brief, id].find((h) => !taken.has(h)) ?? `${c.provider}/${id}`;
    taken.add(handle);
    return { ...c, handle };
  });
});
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
  checkProviders().catch(console.error);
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

export async function create(folder: string, { provider, model }: Pick, text: string, then: Choice[]) {
  const t = await invoke<Thread>("create_thread", { folder, provider, model, text, then });
  if (!threads.value.some((x) => x.id === t.id)) put(t);
  return t.id;
}
/** Opens a linked thread with the first model. Each of the others takes over when the one before is done. */
export const handOver = (from: number, to: Choice[], text: string) => invoke("hand_over", { from, to, text });
export const send = (id: number, text: string, then: Choice[]) => invoke("send", { id, text, then });
export const answer = (id: number, item: number, allow: boolean) => invoke("answer", { id, item, allow });
export const stop = (id: number) => invoke("stop", { id });
export const setModel = (id: number, model: string) => invoke("set_model", { id, model });
export const completeFolder = (prefix: string) => invoke<string[]>("complete_folder", { prefix });

/** `/Users/me/code/site` as `~/code/site`. */
export const short = (path: string) => path.replace(/^\/(Users|home)\/[^/]+/, "~");
export const base = (path: string) => path.split("/").filter(Boolean).pop() ?? path;
