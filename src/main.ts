import { openUrl } from "@tauri-apps/plugin-opener";
import { createApp } from "vue";
import App from "./App.vue";
import "./prefs";
import "./style.css";

// Links in replies open in the browser. The app itself never navigates.
for (const type of ["click", "auxclick"]) {
  document.addEventListener(type, (e) => {
    const link = (e.target as Element).closest("a");
    if (!link) return;
    e.preventDefault();
    const href = link.getAttribute("href") ?? "";
    if (/^(https?|mailto):/i.test(href)) openUrl(href).catch(console.error);
  });
}

createApp(App).mount("#app");
