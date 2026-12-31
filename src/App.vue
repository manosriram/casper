<script setup lang="ts">
import { useEventListener } from "@vueuse/core";
import { ref } from "vue";
import { load, open, settings, thread } from "./backend";
import { prefs } from "./prefs";
import Chat from "./components/Chat.vue";
import NewThread from "./components/NewThread.vue";
import Settings from "./components/Settings.vue";
import Sidebar from "./components/Sidebar.vue";

const ready = ref(false);
const failed = ref("");
load().then(() => (ready.value = true), (e) => (failed.value = String(e)));

useEventListener(window, "keydown", (e) => {
  if (!(e.metaKey || e.ctrlKey) || e.shiftKey || e.altKey) return;
  if (e.key === "n") open(null);
  else if (e.key === ",") settings.value = settings.value ? null : "appearance";
  else if (e.key === "b" || e.key === "\\") prefs.sidebar = !prefs.sidebar;
  else return;
  e.preventDefault();
});
</script>

<template>
  <p v-if="failed" role="alert" class="p-16 text-destructive select-text">casper couldn't load its threads: {{ failed }}</p>
  <main v-else-if="ready" class="flex h-full">
    <Sidebar v-if="prefs.sidebar" />
    <Settings v-if="settings" />
    <Chat v-else-if="thread" :thread="thread" />
    <NewThread v-else />
  </main>
</template>
