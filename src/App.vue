<script setup lang="ts">
import { useEventListener } from "@vueuse/core";
import { ref } from "vue";
import { load, open, thread } from "./backend";
import Chat from "./components/Chat.vue";
import NewThread from "./components/NewThread.vue";
import Sidebar from "./components/Sidebar.vue";

const ready = ref(false);
const failed = ref("");
load().then(() => (ready.value = true), (e) => (failed.value = String(e)));

useEventListener(window, "keydown", (e) => {
  if (e.code !== "KeyN" || !(e.metaKey || e.ctrlKey) || e.shiftKey || e.altKey) return;
  e.preventDefault();
  open(null);
});
</script>

<template>
  <p v-if="failed" role="alert" class="p-16 text-destructive select-text">casper couldn't load its threads: {{ failed }}</p>
  <main v-else-if="ready" class="flex h-full">
    <Sidebar />
    <Chat v-if="thread" :thread="thread" />
    <NewThread v-else />
  </main>
</template>
