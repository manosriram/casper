<script lang="ts">
import MarkdownIt from "markdown-it";
import { tokens } from "@/highlight";

// Raw HTML is escaped and `javascript:` links are refused by markdown-it. Images are off: loading one would tell its host.
const md = new MarkdownIt({ html: false, linkify: true }).disable("image");
const esc = md.utils.escapeHtml;
md.renderer.rules.fence = (all, i, _options, env) => {
  const { content, info } = all[i];
  const lines = env?.plain ? null : tokens(content.replace(/\n$/, ""), info.trim().split(/\s/)[0].toLowerCase());
  const code = lines
    ? lines
        .map((l) =>
          l
            .map((t) => {
              const style = Object.entries(t.htmlStyle ?? {}).map(([k, v]) => `${k}:${v}`).join(";");
              return `<span class="shiki-token" style="${esc(style)}">${esc(t.content)}</span>`;
            })
            .join(""),
        )
        .join("\n")
    : esc(content);
  return `<pre><code>${code}</code></pre>`;
};
</script>

<script setup lang="ts">
import { computed } from "vue";
const props = defineProps<{ text: string; streaming?: boolean }>();
const html = computed(() => md.render(props.text, { plain: props.streaming }));
</script>

<template>
  <div class="md" :class="{ caret: streaming }" v-html="html" />
</template>
