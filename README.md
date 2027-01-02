<div align="center">
  <img src="designs/app-icon.png" width="112" alt="App icon: Wisp, a white ghost with a ribbon tail">
  <h1>casper</h1>
  <p>A desktop client for running AI coding agents across your own machines.</p>
</div>

casper brings Claude Code, OpenCode and Antigravity into a single chat interface. It runs their own CLIs, on your computer or on remote machines over SSH, and shows you which agents are working and which are waiting for a decision.

> [!NOTE]
> casper is in early development. There is no release yet, so you build it yourself.

## Features

- **Concurrent threads.** Run dozens of agents side by side. Threads that need approval move to the top.
- **Structured output.** Messages, tool calls and file diffs are rendered natively instead of as terminal output.
- **Explicit permissions.** Review the exact command or edit before approving or denying it.
- **Agents that ask other agents.** Mention a model or a machine, such as `@opus` or `@homelab`, and the agent you're talking to gives it a job in a linked thread that knows the conversation. It can give several at once, waits for all of them, and answers you with the results.
- **Remote machines.** Run agents on any host reachable over Tailscale and SSH. When you add one, casper installs the agents you use on your Mac and opens your browser to sign in to them. They carry on when the connection drops, such as while your laptop sleeps, and casper catches up when it's back.
- **Shared integrations.** Connect a service once and make it available to every agent through MCP: Backrest, Immich, email over IMAP (several accounts), Brave Search and Swiggy.
- **Live preview.** View the application an agent is building next to the conversation.
- **casper for Android.** Follow, answer and start threads from your phone over Tailscale, with Live Preview. Turn on Device Bridge and agents can read your texts, call log and notifications.

## Build

You need [Rust](https://rustup.rs), and cargo-packager for the app bundle:

```sh
cargo install cargo-packager --version 0.11.8 --locked
make install   # builds casper.app and copies it to /Applications
```

`make dev` runs casper with its own database, and `make test` runs the tests, which need Node.js. `make help` lists the rest.

The Android app is in `android/`. Build it with `cd android && ./gradlew assembleDebug`, then pair it with the address and code shown in casper's Settings under Phone.

## Architecture

| Layer | Technology |
| --- | --- |
| Interface | Rust, GPUI, gpui-kit |
| Live preview | The system web view, through wry |
| Core | Rust, Tokio |
| Storage | SQLite, system keychain |
| Remote transport | SSH over Tailscale |

The Rust core starts each CLI, translates its native protocol into a common set of events, and streams them to the interface. The agents keep their own reasoning loops, tools and authentication. casper does not proxy model traffic or require an account.

| Agent | Protocol |
| --- | --- |
| Claude Code | `stream-json` over stdio |
| OpenCode | Agent Client Protocol over stdio |
| Antigravity | Agent Client Protocol over stdio |

## Security

- Threads and settings are stored locally.
- Integration credentials are kept in the system keychain and are not passed to agents.
- Backrest, Immich, email and Brave Search are read-only. Swiggy can place orders, so casper itself holds each of its actions until you approve it, whichever agent asked.
- Signing in to an agent on another machine happens in your own browser. casper only opens that agent's own sign-in page.
- The integration server listens on the loopback interface only, with a separate access token for each thread.
- The phone server listens only on this Mac's Tailscale address, and only while Phone is turned on. It needs the pairing code, which you can replace at any time. Device Bridge is read-only.

## Roadmap

| Phase | Scope | Status |
| --- | --- | --- |
| 1 | Desktop application with local Claude Code threads | Done |
| 2 | OpenCode, Antigravity and model handoff | Done |
| 3 | Remote machines over SSH | Done |
| 4 | Integrations: Backrest, Immich, email, Brave Search and Swiggy | Done |
| 5 | Live preview for web applications | Done |
| 6 | Live preview for Android and desktop applications | Planned |
| 7 | casper for Android | Done |

macOS is the first supported platform, followed by Linux.
