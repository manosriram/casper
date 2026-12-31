// Syntax highlighting. Languages load when first needed; until then code shows plain.
import { bundledLanguages, bundledLanguagesAlias, createHighlighter, type BundledLanguage, type ThemedToken } from "shiki";
import { createJavaScriptRegexEngine } from "shiki/engine/javascript";
import { ref } from "vue";

const highlighter = createHighlighter({
  themes: ["github-light", "github-dark"],
  langs: [],
  engine: createJavaScriptRegexEngine({ forgiving: true }), // the default engine needs WebAssembly, which our CSP blocks
});
type Highlighter = Awaited<typeof highlighter>;
let ready: Highlighter | undefined;
const loaded = ref(new Set<string>());
const asked = new Set<string>();

/** The mockup's code colours, over GitHub's: keywords, functions, and constants left plain. */
const colorReplacements = {
  "github-light": { "#d73a49": "#1f66d1", "#6f42c1": "#9c4526", "#005cc5": "#21211f" },
  "github-dark": { "#f97583": "#7cb0ff", "#b392f0": "#e08a6b", "#79b8ff": "#ecebe8" },
};

const MAX = 50_000; // characters; longer code stays plain

/** Lines of coloured tokens, or `null` while the language loads or when it isn't known. */
export function tokens(code: string, lang: string): ThemedToken[][] | null {
  if (code.length > MAX || !(lang in bundledLanguages || lang in bundledLanguagesAlias)) return null;
  if (loaded.value.has(lang) && ready)
    return ready.codeToTokens(code, {
      lang: lang as BundledLanguage,
      themes: { light: "github-light", dark: "github-dark" },
      defaultColor: false,
      colorReplacements,
    }).tokens;
  if (!asked.has(lang)) {
    asked.add(lang);
    highlighter
      .then(async (h) => {
        await h.loadLanguage(lang as BundledLanguage);
        ready = h;
        loaded.value = new Set(loaded.value).add(lang);
      })
      .catch(console.error);
  }
  return null;
}

export const langOf = (path = "") => path.split(".").pop()?.toLowerCase() ?? "";
