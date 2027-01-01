<div align="center">
  <img src="designs/app-icon.png" width="112" alt="App icon: Wisp, a white ghost with a ribbon tail">
  <h1>casper</h1>
  <p>A desktop client for running AI coding agents across your own machines.</p>
</div>

casper brings Claude Code, OpenCode and Antigravity into a single chat interface. It runs the CLIs you already have installed, on your computer or on remote machines over SSH, and shows you which agents are working and which are waiting for a decision.

> [!NOTE]
> casper is in early development. There is no release yet, and the sections below describe the intended design.

## Features

- **Concurrent threads.** Run dozens of agents side by side. Threads that need approval move to the top.
- **Structured output.** Messages, tool calls and file diffs are rendered natively instead of as terminal output.
- **Explicit permissions.** Review the exact command or edit before approving or denying it.
- **Agents that ask other agents.** Mention a model or a machine, such as `@opus` or `@homelab`, and the agent you're talking to gives it a job in a linked thread that knows the conversation. It can give several at once, waits for all of them, and answers you with the results.
- **Remote machines.** Run agents on any host reachable over Tailscale and SSH. Only the agent CLI is required on the host. They carry on when the connection drops, such as while your laptop sleeps, and casper catches up when it's back.
- **Shared integrations.** Connect a service once and make it available to every agent through MCP.
- **Live preview.** View the application an agent is building next to the conversation.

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
- Integration actions that modify data require approval, enforced by casper.
- The integration server listens on the loopback interface only, with a separate access token for each thread.

## Roadmap

| Phase | Scope | Status |
| --- | --- | --- |
| 1 | Desktop application with local Claude Code threads | Done |
| 2 | OpenCode, Antigravity and model handoff | Done |
| 3 | Remote machines over SSH | Done |
| 4 | Integrations, starting with Backrest and Immich | Done |
| 5 | Live preview for web applications | Done |
| 6 | Live preview for Android and desktop applications | Planned |

macOS is the first supported platform, followed by Linux.
