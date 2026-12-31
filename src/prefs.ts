// Preferences: how casper looks and what new threads start with. Kept by the webview, not the backend.
import { reactive, watch } from "vue";
import type { Provider } from "./backend";

const defaults = {
  theme: "system" as "light" | "dark" | "system",
  size: 14,
  density: "compact" as "compact" | "comfortable",
  /** Whether the left sidebar is visible. */
  sidebar: true,
  /** Open Live Preview automatically when an agent starts a dev server. */
  autoPreview: true,
  /** Width of the Live Preview split pane in pixels. */
  previewWidth: 432,
  /** The model new threads start with, or `null` for the last one used. */
  start: null as { provider: Provider; model: string } | null,
  /** The machine new threads start on, or `null` for this machine. */
  defaultMachine: null as number | null,
  /** CLIs switched off in Settings. */
  off: [] as Provider[],
};

export function stored<T>(key: string, fallback: T): T {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "null") ?? fallback;
  } catch {
    return fallback;
  }
}

export const prefs = reactive({ ...defaults, ...stored("prefs", {}) });

const system = matchMedia("(prefers-color-scheme: dark)");
function apply() {
  const root = document.documentElement;
  root.dataset.theme = prefs.theme === "system" ? (system.matches ? "dark" : "light") : prefs.theme;
  root.style.setProperty("--msg", `${prefs.size}px`);
}
apply();
system.addEventListener("change", apply);
watch(prefs, () => {
  localStorage.setItem("prefs", JSON.stringify(prefs));
  apply();
});
