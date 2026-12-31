import { choices, threads, type Pick } from "./backend";
import { is } from "./mentions";
import { prefs } from "./prefs";

/** The model a new thread starts with: the default, else the last one used, else the first there is. */
export function startWith(): Pick | undefined {
  const usable = (p: Pick | null | undefined) =>
    p && choices.value.find((c) => is(c, p));
  return usable(prefs.start) ?? usable(threads.value[0]) ?? choices.value[0];
}
