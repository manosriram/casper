// `@model` in a message: which models it names, and who gets it.
import { choices, type Choice, type Provider } from "./backend";

const MENTION = /(^|[\s(])@([\w./:-]*\w)/g;
/** Endings many models share, so they name none. */
const VARIANT = /^(low|medium|high|xhigh|max|free)$/;

/** `Opus 5.6` and `opus-5.6` as `opus-5-6`. */
export const tidy = (s: string) => s.toLowerCase().replace(/[\s.:]+/g, "-");

/** The model `@name` means: its handle, a CLI's own short name (`opus`), or any part of its id (`neon`, `opus-5`). */
export function find(name: string): Choice | undefined {
  const t = tidy(name);
  const all = choices.value;
  const exact = all.find((c) => c.alias === t) ?? all.find((c) => tidy(c.handle) === t);
  if (exact || !/^[a-z]/.test(t) || VARIANT.test(t)) return exact;
  return all.find((c) => `-${tidy(c.model.split("/").pop()!)}-`.includes(`-${t}-`));
}

/** The models `text` names, in order and once each, under the names it uses. */
export function mentions(text: string): Choice[] {
  const found: Choice[] = [];
  for (const [, , name] of text.matchAll(MENTION)) {
    const c = find(name);
    if (c && !found.some((f) => is(f, c))) found.push({ ...c, handle: name });
  }
  return found;
}

/** `text` in pieces, with the ones that name a model marked. */
export function pieces(text: string): { text: string; model?: boolean }[] {
  const out: { text: string; model?: boolean }[] = [];
  let end = 0;
  for (const m of text.matchAll(MENTION)) {
    if (!find(m[2])) continue;
    const start = m.index + m[1].length;
    out.push({ text: text.slice(end, start) }, { text: `@${m[2]}`, model: true });
    end = m.index + m[0].length;
  }
  return [...out, { text: text.slice(end) }];
}

/** Threads from before versions were listed are saved under the short name. */
export const is = (c: Choice, p?: { provider: Provider; model: string }) =>
  c.provider === p?.provider && (c.model === p.model || c.alias === p.model);
