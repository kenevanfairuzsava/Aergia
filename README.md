# Aergia

Aergia is a local-first Windows desktop app that automates your permitted daily attendance
check-ins and verifies every result against the real website.

## Tech stack

- **Tauri 2 + Rust** — desktop shell and all business logic
- **Svelte + TypeScript + Vite** (SvelteKit in static/SPA mode) — frontend UI only
- SQLite, chromiumoxide, Windows DPAPI, tracing — added as later phases land

## Repository layout

```
Cargo.toml        # Rust workspace (core + src-tauri)
core/             # aergia-core: business logic, no Tauri dependency
src-tauri/        # aergia: the Tauri shell binary, depends on aergia-core
src/              # SvelteKit frontend (UI only, built with Vite, SPA fallback)
static/           # static frontend assets
```

The Rust code is split into two crates so the business logic (`core/`) never depends on Tauri
or the webview, and can be tested on its own. `src-tauri/` is a thin shell that wires Tauri
commands to `aergia-core` and hosts the Svelte frontend.

## Prerequisites

- Windows 10/11
- [Rust](https://www.rust-lang.org/tools/install) (stable, MSVC toolchain) + the Visual Studio
  Build Tools "Desktop development with C++" workload
- [Node.js](https://nodejs.org/) + npm (build-time only, for the Vite/SvelteKit frontend — no
  Node.js runtime ships in the packaged app)
- Tauri CLI: `cargo install tauri-cli --version "^2" --locked`

## Build and run locally

```sh
npm install        # frontend build-time dependencies
cargo tauri dev     # runs the Vite dev server and launches the Aergia desktop window
```

To check the Rust workspace or the frontend on their own:

```sh
cargo build --workspace    # compiles core + src-tauri
cargo test --workspace     # runs Rust tests
npm run build               # production frontend build (static SPA output in build/)
```

## Packaging

```sh
cargo tauri build
```

Produces a Windows MSI/NSIS installer via the Tauri bundler. No Electron, bundled Chromium, or
Node.js runtime is included in the packaged app.

## Setup and safety

See [docs/setup-and-safety.md](docs/setup-and-safety.md) for the full walkthrough (adding a
site, confirming selectors, allowlist and compliance flags, scheduling, history/export) and the
safety guardrails Aergia enforces (what it will and will not automate).
