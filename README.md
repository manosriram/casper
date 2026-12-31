<img src="designs/app-icon.png" width="96" alt="Wisp, a white ghost with a ribbon tail">

# casper

A calm desktop app for running coding agents on your own machines: Claude Code, OpenCode and Antigravity, side by side, with no raw terminal.

> Early days: nothing to install yet.

## What it will do

- Run many agent threads at once and show which ones need you
- Show edits as diffs, and ask before an agent does something that needs permission
- Hand a thread to another model with `@model`
- Run agents on your other machines over Tailscale and SSH, with no daemon to install
- Give every agent the same integrations, starting with Backrest and Immich
- Preview what an agent is building next to the chat

## Built with

Tauri 2, Rust, Vue 3, Tailwind and shadcn-vue.

The ghost is Wisp.
