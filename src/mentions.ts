// `@model` and `@machine` in a message: which models/machines it names, and who gets it.
import { choices, choicesFor, machines, type Choice, type MachineStatus, type Pick, type Provider } from "./backend";

const MENTION = /(^|[\s(])@([\w./:-]*\w)/g;
/** Endings many models share, so they name none. */
const VARIANT = /^(low|medium|high|xhigh|max|free)$/;

/** `Opus 5.6` and `opus-5.6` as `opus-5-6`. */
export const tidy = (s: string) => s.toLowerCase().replace(/[\s.:]+/g, "-");

export function findMachine(name: string): MachineStatus | undefined {
  const t = name.toLowerCase();
  return machines.value.find((m) => m.name.toLowerCase() === t);
}

/** The model `@name` means: its handle, a CLI's own short name (`opus`), or any part of its id (`neon`, `opus-5`). */
export function find(name: string, machineId?: number | null): Choice | undefined {
  const t = tidy(name);
  const all = machineId !== undefined ? choicesFor(machineId) : choices.value;
  const fallback = all.length ? all : choices.value;
  const exact = fallback.find((c) => c.alias === t) ?? fallback.find((c) => tidy(c.handle) === t);
  if (exact || !/^[a-z]/.test(t) || VARIANT.test(t)) return exact;
  return fallback.find((c) => `-${tidy(c.model.split("/").pop()!)}-`.includes(`-${t}-`));
}

/**
 * The targets `text` names, in order.
 * Supports pairing models with machines:
 * - `"Get docs verified from @neon-medium on @homelab"` -> `neon-medium` running on `homelab`
 * - `"on @homelab use @opus"` -> `opus` running on `homelab`
 * - `"run tests on @homelab"` -> current/default model running on `homelab`
 */
export function mentions(text: string, own?: Pick, currentMachineId?: number | null): Choice[] {
  const tokens: ({ kind: "model"; choice: Choice } | { kind: "machine"; machine: MachineStatus })[] = [];
  for (const [, , name] of text.matchAll(MENTION)) {
    const m = findMachine(name);
    if (m) {
      tokens.push({ kind: "machine", machine: m });
      continue;
    }
    const c = find(name);
    if (c) tokens.push({ kind: "model", choice: { ...c, handle: name } });
  }

  const out: Choice[] = [];
  let pendingMachine: MachineStatus | undefined;

  for (let i = 0; i < tokens.length; i++) {
    const tok = tokens[i];
    if (tok.kind === "machine") {
      // Attach to the immediately preceding model if it has no machine yet, else hold for the next model.
      const prev = out[out.length - 1];
      if (prev && !prev.machine_id && i > 0 && tokens[i - 1].kind === "model") {
        prev.machine_id = tok.machine.id;
        prev.machine_name = tok.machine.name;
      } else {
        pendingMachine = tok.machine;
      }
      continue;
    }
    const nextTok = tokens[i + 1];
    let targetMachine = pendingMachine;
    if (!targetMachine && nextTok?.kind === "machine") {
      targetMachine = nextTok.machine;
      i++; // consume the paired machine token
    }
    pendingMachine = undefined;
    const resolved = targetMachine ? (find(tok.choice.handle, targetMachine.id) ?? tok.choice) : tok.choice;
    const item: Choice = {
      ...resolved,
      handle: tok.choice.handle,
      machine_id: targetMachine?.id,
      machine_name: targetMachine?.name,
    };
    if (!out.some((f) => is(f, item) && (f.machine_id ?? currentMachineId) === (item.machine_id ?? currentMachineId))) {
      out.push(item);
    }
  }

  // Standalone `@machine` with no model tagged: hand over to that machine using the current/default model.
  if (pendingMachine) {
    const avail = choicesFor(pendingMachine.id);
    const chosen =
      (own && avail.find((c) => is(c, own))) ??
      avail[0] ??
      (own ? { provider: own.provider, model: own.model, name: own.model, handle: pendingMachine.name } : undefined);
    if (chosen) {
      out.push({
        ...chosen,
        handle: pendingMachine.name,
        machine_id: pendingMachine.id,
        machine_name: pendingMachine.name,
      });
    }
  }

  return out;
}

/** `text` in pieces, with recognized `@model` and `@machine` tokens marked for inline pill rendering (without `@`). */
export function pieces(text: string): { text: string; model?: Choice; machine?: MachineStatus }[] {
  const out: { text: string; model?: Choice; machine?: MachineStatus }[] = [];
  let end = 0;
  for (const m of text.matchAll(MENTION)) {
    const name = m[2];
    const machine = findMachine(name);
    const model = machine ? undefined : find(name);
    if (!machine && !model) continue;
    const start = m.index + m[1].length;
    if (start > end) out.push({ text: text.slice(end, start) });
    if (machine) out.push({ text: machine.name, machine });
    else if (model) out.push({ text: name, model });
    end = m.index + m[0].length;
  }
  if (end < text.length) out.push({ text: text.slice(end) });
  return out;
}

/** Threads from before versions were listed are saved under the short name. */
export const is = (c: Choice, p?: { provider: Provider; model: string }) =>
  c.provider === p?.provider && (c.model === p.model || c.alias === p.model);
