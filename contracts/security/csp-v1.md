# Aergia Content Security Policy — v1 (T23)

What `src-tauri/tauri.conf.json`'s `app.security.csp` is set to, and why.

```
default-src 'self';
script-src 'self';
style-src 'self';
img-src 'self';
font-src 'self';
connect-src 'self' ipc: http://ipc.localhost;
object-src 'none';
base-uri 'none';
form-action 'none';
frame-ancestors 'none'
```

Before this task it was `null` -- the T01 scaffold's unconfigured default,
which applies no CSP at all to the app's own webview.

## Why each directive

- **`default-src 'self'`**: nothing loads from anywhere but the app's own
  bundled frontend unless a more specific directive says otherwise. No
  wildcard sources anywhere in this policy (AC-1).
- **`script-src 'self'`, `style-src 'self'`, `img-src 'self'`,
  `font-src 'self'`**: the built frontend (`npm run build`, checked as
  part of this task) loads every script and stylesheet from its own
  `_app/immutable/...` bundle via `<link>`/`<script src>` tags, and the
  only `<img>` is the favicon, also bundled. Nothing needs `'unsafe-inline'`
  for scripts: SvelteKit's build *does* inject one inline bootstrap
  `<script>` into `index.html`, but Tauri computes and appends that
  script's own sha256 hash to `script-src` automatically at build time
  (`app.security.dangerousDisableAssetCspModification` defaults to
  `false`, i.e. this is on) -- confirmed by `cargo build` succeeding and
  the frontend having no other inline `<script>`/`<style>` tags to hash
  (checked the built `build/index.html` directly).
- **`connect-src 'self' ipc: http://ipc.localhost`**: `ipc:` and
  `http://ipc.localhost` are Tauri's own IPC transport origins (the
  `http://` form is what Windows' WebView2 uses) -- every `invoke(...)`
  call from the frontend goes through one of these, not a real network
  request. This app's own navigation never leaves the bundled frontend:
  the browser a site's check-in actually runs in is a *separate*,
  independently-launched Chrome/Edge window driven over CDP
  (`core::automation::ChromiumoxideDriver`, T07), never the Tauri webview
  itself, so there is no reason for this CSP to allow any `https://`
  origin at all.
- **`object-src 'none'`, `base-uri 'none'`, `form-action 'none'`,
  `frame-ancestors 'none'`**: this app has no `<object>`/`<embed>`
  content, no reason for a page to change its own `<base>`, no HTML
  `<form>` that submits anywhere (every write goes through `invoke`, not
  form submission), and nothing should ever be able to frame this app's
  window. All four are blocked outright rather than scoped to `'self'`.

## Command exposure (AC-2)

`src-tauri/src/lib.rs`'s `invoke_handler(tauri::generate_handler![...])`
previously also registered `greet`, the `create-tauri-app` scaffold's
example command -- unused by the frontend (confirmed by grepping every
`invoke(...)` call site in `src/`). Removed; every other registered
command has a matching `invoke(...)` call site in the frontend.

## Unlisted commands already fail (AC-3)

Verified by reading Tauri 2.13's own dispatch code
(`tauri::Webview::on_message`, in the `tauri` crate's
`src/webview/mod.rs`): a request whose `cmd` isn't in the app's
`invoke_handler` list is rejected with `"Command {cmd} not found"` before
ever reaching application code -- true regardless of ACL/capability
configuration, since this app defines no ACL manifest of its own for
app-level commands (`has_app_acl_manifest` is false; only the `core` and
`opener` plugins' permissions exist in `src-tauri/capabilities/default.json`).
This is Tauri's own behavior, not something this task added -- confirmed,
not just assumed, with an automated test:
`src-tauri/tests/ipc_acl.rs` uses `tauri::test`'s mock runtime to invoke a
command this app genuinely registers (`list_sites`, which succeeds) and
an invented, never-registered command name (which comes back
`Err("Command ... not found")`), against the app's real IPC dispatch --
no live window needed, which matters since this environment's GUI
automation is otherwise unreliable (see project memory).

## Changing this

Bump the version (`csp-v2.md`, ...) when the policy itself changes (a new
directive, a loosened source), and say why, the same way.
