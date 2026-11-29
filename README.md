# stepwright

A phone-shaped (390 × 844) desktop window that runs markdown **runbooks** through the
`opencode` CLI, streams every agent step into cards, and only counts a run as done when the
agent's own `result` block verifies.

![the run screen](docs/screenshot-run.png)

A runbook is a plain text file you write in prose — "do these steps" — whose last line must be
a fenced `result` block listing what was verified. The engine inlines it into a prompt, runs
`opencode run --auto --format json`, parses the NDJSON stream, and shows:

- one card per step, tool call and text block,
- a `verify n/n` card at the end (each item the agent checked, pass/fail + evidence),
- `+/-%` time and tokens against the previous run of the same runbook,
- a raw view of the run log, and a per-runbook `state` file the agent can read back next time.

Runs that end without a `result` block, or with any `pass: false`, are **failed** and save no
state.

## Requirements

| | |
|---|---|
| OS | Windows 10/11 (the window and the icon resource are Windows-shaped today) |
| Node | 18 or newer, on `PATH` |
| opencode | the `opencode` CLI installed, with at least one provider/model configured (its key lives in `~/.config/opencode/opencode.json`) |
| Rust | only to build from source — `rustup` + the MSVC toolchain |

The `.exe` does **not** bundle Node or opencode: it spawns both.

## Install

Download the release archive from [Releases](../../releases) and unzip it — it holds
`stepwright.exe` and `engine\runner.mjs`, and you need both. Or build it:

```powershell
cargo build --release
# target\release\stepwright.exe
```

`cargo build` fetches Rune from its git repo at a pinned revision (see `Cargo.toml`), so the
first build is neither quick nor offline.

The exe is not self-contained: it spawns `node engine\runner.mjs`, so **`engine\runner.mjs` must
sit beside it**. The folder that holds both is the app's "root" — the folder it reads runbooks
from and writes logs into:

```
stepwright\            <- the folder holding the exe; this is the root
├─ stepwright.exe
├─ engine\
│  └─ runner.mjs     <- required; the exe runs this
├─ runbooks\         <- your runbooks (*.md, *.txt)
├─ logs\             <- written for you
└─ .state\           <- written for you
```

If `engine\runner.mjs` is missing, the app falls back to the source tree it was built in (a dev
build sits in `target\debug`, which has no `engine\` of its own). `STEPWRIGHT_ROOT` overrides both.

## Use

1. Start `stepwright.exe`.
2. Press the drawer button (top left) and pick a runbook — that is the whole menu.
3. Press **Run** (top right). Cards stream in; the `verify` card is the verdict.
4. **Log** (top right) shows the raw run log; **Stream** goes back to the cards.
5. The drawer's footer has three rows:
   - `model: …` and `thinking: …` open **Settings** — the model picker, the thinking level, and
     appearance (system/light/dark). It themes the app's own content *and* the window's title bar:
     the bar is Windows' own (caption buttons where Windows puts them), recoloured through DWM to
     match the pick — system follows Windows' setting.
   - `state: …` opens the **State** editor for the selected runbook. **Save** validates the JSON
     first, so a typo never overwrites the file the engine reads.

The drawer also lists **recent runs** (newest first); tapping one opens its log. The remembered
model, thinking level and appearance live in `.state\_model.txt`, `.state\_thinking.txt` and
`.state\_appearance.txt`.

Writing a runbook — front-matter, the `result` contract, and worked examples — is in
[`runbooks/README.md`](runbooks/README.md).

## Point it at your own runbooks

```
STEPWRIGHT_ROOT=D:\my\runbooks-folder
```

The engine reads `runbooks\`, `logs\` and `.state\` from there and keeps them out of this repo,
which is how the app is meant to be used: this repo ships the app plus **example** runbooks only.

## The engine on its own

`engine/runner.mjs` is a normal Node program with no dependencies, and it still works as a CLI:

```powershell
node engine\runner.mjs                      # the old menu
node engine\runner.mjs runbooks\example-shell.example.md   # run one and exit
node engine\runner.mjs --ui                 # NDJSON on stdout, for a GUI
node --check engine\runner.mjs              # the only syntax check
```

`--ui` is what the app uses; the contract is in [`docs/UI-CONTRACT.md`](docs/UI-CONTRACT.md).
That document is enough to write another UI without reading the source.

## What a run costs

Every run is a real `opencode` call with your provider and your key. In particular:
**a runbook can post, upload, buy or delete things.** Only run runbooks you have read, and keep
the ones with side effects out of shared folders. The example runbooks here are deliberately
harmless (shell reads, one public page fetch).

Your provider key is never read, printed or logged by this app — it stays in opencode's own
config file. Run logs do contain the runbook's own text and the agent's output, so treat
`logs\` (and any secret a runbook mentions) as private.

## Debugging / tests

The window renders headless, which is how every milestone in `PLAN-app.md` was checked:

```powershell
.\target\release\stepwright.exe --scene running --snap out.png --tree out.json
.\target\release\stepwright.exe --scene settings|state|run --snap out.png
```

`--snap`/`--tree`/`--script`/`--realtime` come from the `tooling` feature in `Cargo.toml`, which
is deliberately left on in release builds so the shipped exe is the exe that can be tested.

## License

MIT — see [`LICENSE`](LICENSE). Rune and the six patched crates under `vendor/` keep their own
licenses; see [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
