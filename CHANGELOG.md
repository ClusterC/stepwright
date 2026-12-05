# Changelog

Notable changes to `stepwright`. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the version numbers are the ones in `Cargo.toml`.

## [0.1.0] — 2026-12-05

First public cut. The window, the engine and the runbook contract in one repo.

### Added

- **The app** (`src/main.rs`): a 390 × 844, non-resizable window under Windows' own title bar
  (caption buttons where Windows puts them), recoloured through DWM to follow the app's appearance
  pick, which spawns `node engine/runner.mjs --ui` and draws its NDJSON events as cards — one per step,
  tool call and text block, a `verify n/n` card, and a `done` card with time/token deltas against
  the previous run of the same runbook.
- **Drawer**: runbook list, the remembered model and thinking level, and recent runs from
  `logs/index.jsonl` (tapping one opens its log).
- **Settings**: the model picker, the thinking level, appearance (system / light / dark,
  remembered in `.state/_appearance.txt`), and two set-once controls — **Reload runbooks**, which
  re-scans `runbooks/` while keeping the selected runbook by name, and a **delete sessions**
  toggle that removes the sessions scripted runs create from `opencode`'s store after each run
  (`d on` / `d off`, remembered in `.state/_delete.txt`, on by default). A separate
  **State** screen edits `.state/<runbook>.json`, validating the JSON before it saves.
- **Stop**: while a run streams the Run button becomes **Stop**; two taps cancel it. Stop kills the
  run's whole process tree (`taskkill /T`), so the agent really dies rather than lingering orphaned,
  and a stopped run is not written to `logs/index.jsonl`. The `done` event carries `stopped: true`
  and the summary card reads "stopped".
- **The engine** (`engine/runner.mjs`): dependency-free Node, runnable as a plain CLI
  (`node engine/runner.mjs`, `node engine/runner.mjs <file>`) or as a GUI backend (`--ui`). The
  contract is [`docs/UI-CONTRACT.md`](docs/UI-CONTRACT.md).
- **The result contract**: a run only counts as done when the agent's last message ends with a
  fenced `result` block whose `verify` array is non-empty and all `pass: true`; only then is the
  runbook's `state` saved. A run that finishes without the block (a long run can compact the
  instruction away) is asked for it once more in the same session before the verdict, instead of
  failing work that actually got done.
- **Docs**: [`README.md`](README.md), [`runbooks/README.md`](runbooks/README.md) (how to write
  one) and two safe example runbooks.
- **Icon**: `assets/icon.png` / `assets/icon.ico`, stamped into the exe by `build.rs`.

### Fixed

- A release build is now a windowed app (`windows_subsystem`): launching it no longer opens a
  console window, and the `node` child it spawns is created with `CREATE_NO_WINDOW` so it does not
  open one either.
- The appearance picker is remembered across restarts (`.state/_appearance.txt`) instead of
  resetting to `system` on every launch.
- Changing appearance no longer leaves the title bar on the old colour until a restart: Windows 10
  keeps the caption it last drew, so the DWM attribute is followed by a `WM_NCACTIVATE` bounce.
- Closing the window mid-run no longer leaves the agent running orphaned: the engine's stdin closes
  with the app and it kills the run's process tree.
- A run that did its work could still be reported **failed**. The result block was read only as
  `item`/`pass`/`note`, so a block that named its items `action`/`result`/`evidence` — or that marked
  a step the runbook says to skip (nothing to post, no change) as `skipped` — was scored `0/N`. Both
  shapes are read now, the prompt states the keys, and a skipped step counts as passing.
- The retry that asks a session for a missing `result` block passed `--model` on top of the one
  already in the command line; `opencode` rejects a repeated flag, so that retry never ran.
- `runbooks/README.md` was listed and runnable as a runbook; it is documentation, and Run on it sent
  the docs to the model. The folder's `README.md` is skipped now.
- The toolbar could stay on **Stopping…** (or keep **Stop** up) forever when the engine exited: the
  app never noticed the end of its output stream, which it does now, with a message saying so.
- Recent runs showed only `HH:MM`, so two attempts from different days looked identical; the row
  shows the date too (`12-05 07:16`).

### Notes

- The title bar needs two Win32 calls (`DwmSetWindowAttribute`, `SendMessageW`), so `main.rs` is
  `#![deny(unsafe_code)]` rather than `forbid` — that one helper is the only `unsafe` in the crate.

- Rune is pinned to a git revision, and its six patched crates are vendored under `vendor/`
  (see [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)). Bumping Rune means copying those
  crates over in the same commit.
- `--snap` / `--tree` / `--script` / `--realtime` stay enabled in release builds (`tooling`
  feature) so the shipped exe is the one that can be verified.
- Windows-only for now: the window, the icon resource and the launcher are Windows-shaped.
