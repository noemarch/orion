# Orion

<p align="center">
  <strong>Orchestrated Remote Integration &amp; Orchestration Node</strong><br>
  <em>The local-first AI agent orchestrator and multi-device control deck.</em>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-666666?labelColor=333333" alt="MIT license"></a>
  <a href="#architecture"><img src="https://img.shields.io/badge/desktop-GPUI%20%7C%20pure%20Rust-blue?labelColor=222222" alt="GPUI, pure Rust"></a>
  <a href="#supported-agents"><img src="https://img.shields.io/badge/agents-Claude%20%7C%20Codex%20%7C%20Agy%20%7C%20OpenCode-emerald?labelColor=222222" alt="Supported Agents"></a>
</p>

---

## What is Orion?

Orion is a standalone, local-first control center for autonomous and interactive AI coding agents. Run multiple agents in parallel across separate git worktrees, monitor their thoughts and tool executions as clean conversational chat turns, approve permissions with a tap, and instantly drop into live terminal sessions whenever you need low-level control.

Orion brings the best concepts of modern agent tooling together into an independent, high-performance architecture:
- **Zero Daemon Dependencies:** Does not depend on external terminal multiplexers. Orion natively allocates PTYs and supervises processes using Rust.
- **Native GPUI Desktop App:** A pure-Rust desktop application for macOS, Windows, and Linux. No web view, no JavaScript, no bundler.
- **Remote & Headless:** The same engine runs headless through `orion serve` over your private Tailscale tailnet or LAN, with `orion-rt` for agent-facing CLI control and device pairing from Settings → Devices.
- **Bring Your Own Subscriptions:** Works directly with the agent CLIs you already have authenticated (`claude`, `codex`, `opencode`, `cursor`, `grok`, etc.). No extra tokens or subscription markups.
- **Private & Telemetry-Free:** Your code, transcripts, and credentials never touch a remote SaaS server.

---

## Key Features

<table>
  <tr>
    <td width="50%" valign="top">
      <b>Dual-Lens: Chat Clarity &amp; Live Terminal</b><br>
      Reads native agent session records (Claude Code JSONL, Codex rollout, OpenCode SQLite) to render formatted Markdown, syntax-highlighted code, diffs, and math. One click toggles to the live PTY terminal, drawn by the same Rust engine that runs the agents.
    </td>
    <td width="50%" valign="top">
      <b>One-Tap Prompt Approvals</b><br>
      Elevates tool approval requests (`git push`, file edits, shell commands) and multi-choice questions into interactive cards you can answer with one click.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <b>Isolated Git Worktrees</b><br>
      Spawn multiple agents in parallel on the same repository without merge collisions. Each agent receives its own dedicated branch and working directory.
    </td>
    <td width="50%" valign="top">
      <b>Mobile Touch Key Bar</b><br>
      On touch devices, Orion renders a sticky modifier and shortcut bar (Esc, Tab, Ctrl, Alt, Shift, arrows, Enter, custom combos) so terminal interaction never fights the software keyboard.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <b>Tailscale Remote Access</b><br>
      Reach the gateway over your private tailnet with <code>tailscale serve --https</code>, or stay on the LAN. Devices pair with a short code from Settings → Devices - no account, no cloud service.
    </td>
    <td width="50%" valign="top">
      <b>Source Control, In-App</b><br>
      Review changed files, stage, commit, push, and open a pull request through the <code>gh</code> CLI - no third-party git bindings and no extra Cargo dependencies.
    </td>
  </tr>
</table>

---

## Architecture

```mermaid
graph LR
    subgraph Host ["Your Workstation / Server"]
        subgraph Core ["orion-core (Rust Engine)"]
            PTY["portable-pty<br/>(ConPTY / OpenPTY)"]
            Supervisor["Process Supervisor"]
            Parser["Transcript Watcher<br/>(JSONL / SQLite)"]
            Axum["Axum Web & WS Server"]
        end

        subgraph Agents ["Agent CLIs"]
            Claude["Claude Code"]
            Codex["Codex"]
            OpenCode["OpenCode"]
            Others["Grok / Agy / Cursor"]
        end

        PTY --> Agents
        Supervisor --> Agents
        Parser -. inspects .-> Agents
    end

    subgraph Desktop ["Desktop App"]
        Gpui["orion-ui (GPUI)"]
        Gpui <--> Core
    end

```

---

## Supported Agents

Orion discovers and orchestrates any installed agent CLI on your `PATH`:

| Agent | Interface | Transcript Parsing | Prompt Approvals |
| :--- | :--- | :--- | :--- |
| **Claude Code** | Chat + Terminal | Native JSONL stream | Yes (Tool approvals, questions, plans) |
| **Codex CLI** | Chat + Terminal | Native rollout / DB | Yes (Command allow/deny, prompts) |
| **Antigravity (`agy`)** | Chat + Terminal | Native conversation lock | Yes (Confirmation cards) |
| **OpenCode** | Chat + Terminal | Native OpenCode 2 SQLite DB | Yes |
| **Cursor CLI** | Chat + Terminal | Native history index | Terminal interaction |
| **Grok Build** | Chat + Terminal | Update log stream | Terminal interaction |
| **omp / omo / pi** | Chat + Terminal | Native JSONL records | Yes (Dialogs, approvals) |
| **Hermes / Devin CLI** | Chat + Terminal | SQLite session store | Terminal interaction |
| **Standard Shell** | Live Terminal | Direct PTY stdout/stdin | Direct terminal keys |

---

## Quickstart

### 1. Prerequisites
- **Rust 1.92+** (installed via [rustup](https://rustup.rs))
- **Zig 0.17.x** (required to build the vendored `libghostty-vt` terminal engine)
- At least one authenticated agent CLI on your `PATH` (e.g. `claude`, `codex`, `opencode`)

### 2. Development Setup

Clone and build:
```bash
cd C:\rust-projects\orion
cargo build --workspace
```

Run the desktop app:
```bash
cargo run --bin orion-ui
```

Run in Headless Server mode (for remote devboxes or Tailscale):
```bash
cargo run --bin orion -- serve --port 7317
```

### 3. Remote Access
1. Ensure [Tailscale](https://tailscale.com) is running on the host - or use the LAN address.
2. Start the headless gateway: `cargo run --bin orion -- serve --port 7317`.
3. Authenticate: set `ORION_TOKEN` in the server environment, or pair a device from the desktop app (Settings → Devices → "Pair new device").
4. Expose it remotely with `tailscale serve --https` - never `tailscale funnel`. See [docs/pairing.md](docs/pairing.md).

---

## Project Structure

```
orion/
├── crates/orion-core/       # Core Rust engine: PTY, runtime daemon, transcripts, Axum
├── crates/orion-ui/         # Native GPUI shell: workspace, chat, terminal, diff
├── crates/libghostty-vt/    # Vendored terminal emulator (built with Zig)
├── docs/                    # Architecture, ADRs, agent guides, performance records
├── PLAN.md                  # Superseded architecture thesis (see docs/architecture.md)
└── AGENTS.md                # System invariants, security rules, and contributor guidelines
```

---

## License

[MIT](LICENSE) © 2026 Orion Contributors.
