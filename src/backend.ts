// The Rust backend, and the state the UI keeps of it.
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { computed, reactive, ref } from "vue";

export type Status = "permission" | "working" | "idle";
export type Thread = { id: number; title: string; folder: string; model: string; status: Status };
export type Hunk = { oldStart?: number; newStart?: number; lines: string[] };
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
  | Of<"tool", ToolBody>
  | Of<"permission", PermissionBody>;
type Update =
  | { type: "items"; items: Item[] }
  | { type: "item"; item: Item }
  | { type: "text"; id: number; delta: string };

export const threads = ref<Thread[]>([]);
export const models = ref<string[]>([]);
/** The open thread's id, or `null` on New Thread. */
export const current = ref<number | null>(null);
export const thread = computed(() => threads.value.find((t) => t.id === current.value));
export const items = ref<Item[]>([]);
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
  [threads.value, models.value] = await Promise.all([invoke<Thread[]>("threads"), invoke<string[]>("models")]);
}

let channel: Channel<Update> | undefined;

export async function open(id: number | null) {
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

export async function create(folder: string, model: string, text: string) {
  const t = await invoke<Thread>("create_thread", { folder, model, text });
  if (!threads.value.some((x) => x.id === t.id)) put(t);
  return t.id;
}
export const send = (id: number, text: string) => invoke("send", { id, text });
export const answer = (id: number, item: number, allow: boolean) => invoke("answer", { id, item, allow });
export const stop = (id: number) => invoke("stop", { id });
export const setModel = (id: number, model: string) => invoke("set_model", { id, model });

/** `/Users/me/code/site` as `~/code/site`. */
export const short = (path: string) => path.replace(/^\/(Users|home)\/[^/]+/, "~");
export const base = (path: string) => path.split("/").filter(Boolean).pop() ?? path;
