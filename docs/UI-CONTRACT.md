# UI contract — `engine/runner.mjs --ui`

The engine is one dependency-free Node file. With `--ui` it prints **one JSON object per line
(NDJSON) on stdout** and moves everything human-readable to stderr, so a UI can be written
without reading the engine, and a log of the stream is also a valid terminal session.

```powershell
node engine\runner.mjs --ui            # menu loop; a GUI answers the asks
node engine\runner.mjs --ui runbooks\example-shell.example.md   # one run, then exit
```

Every status line a human would read (the step banners, `verify 3/3`, the run summary) is on
stderr and is **not** part of the contract: parse stdout only.

## Input

The engine answers a `menu` and each `ask` by reading **one line** from stdin. `write` the
answer, then `\n`:

| line | meaning |
|---|---|
| a number | index into the `menu` event's `runbooks` array, 1-based |
| an exact filename from that array | that runbook |
| a path that exists | that file, wherever it is |
| `m <model-id>` | remember this model for later runs (`m default` clears it) |
| `t <low\|medium\|high\|...>` | remember this thinking variant (`t default` clears it) |
| `d on` / `d off` | delete each finished run's session, or keep it (remembered; on by default) |
| `r` | re-scan `runbooks/` and emit `menu` again (a reload) |
| `cancel` | stop the running run now |
| `q`, or an empty line on the menu | quit |
| anything else | the engine prints an error to stderr and re-asks the menu |

`cancel` is the exception to "one line per ask": it is read **while a run is streaming**, when no
`ask` is pending, so it never collides with a menu answer. The engine kills the whole child process
tree (on Windows a plain kill leaves the `opencode` grandchild alive), does not write the run to
`logs/index.jsonl`, and emits `done` with `stopped: true`. `r` is an ordinary menu answer (send it
while the engine is at the menu); the next `menu` carries the fresh list.

`m <model>` and `t <level>` exist **only** in `--ui` mode — they are what lets a GUI set the
model without replaying the picker's filter-then-number dialogue. `m` must be an id from the last
`menu` event's `models`; `t` must be one of `variants` for the model already set, so set the model
first. An unknown value comes back as an `error` event and the model/thinking is left as it was.
`d` is `--ui`-only too. With no `--ui`, `m` and `t` open the interactive pickers, which ask over
`ask` like everything else.

When stdin is closed the engine treats the menu answer as `q` and exits — a UI that dies does not
leave the engine hanging.

## Events (stdout, one line each)

| `type` | fields | what a UI does with it |
|---|---|---|
| `menu` | `runbooks[]` (file names, sorted), `model`, `thinking`, `root`, `delete` (bool), `models[]`, `variants[]` | draw the runbook list and the remembered model/level/delete. `models`/`variants` are present in `--ui` only. Arrives again after `m`/`t`/`d`/`r`, with the new value. |
| `ask` | `id` (1, 2, 3…), `prompt` | show `prompt` and send one line back. Non-`--ui` pickers use this too. |
| `run_start` | `runbook` (path relative to `root` when it is inside it), `model` (`id#variant`, or `default`), `log` (absolute path of this run's log) | open the run screen; use `log` to find the raw log later. |
| `block` | `kind` + the fields below | append one card to the stream, in order |
| `verify` | `items[{item, pass, note}]` | draw the check list. Emitted once per run, before `done`, even when it is empty. |
| `done` | `ok` (bool), `stopped` (bool), `ms`, `inTok`, `outTok`, `cost`, `delta` | the verdict card. `stopped` is `true` when a `cancel` ended the run (then `ok` is `false` and nothing was written to `logs/index.jsonl`). `delta` is `{time, tokens}` — percentage strings like `"-12%"`, `"+5%"` — or `null` on the first run. |
| `error` | `message` | a red bar; not necessarily fatal (the run may continue, or the menu may re-ask) |

`block` kinds:

| `kind` | fields | notes |
|---|---|---|
| `step` | `n` | the agent started step `n` |
| `tool` | `tool`, `input` | one call, de-duplicated by the engine; `input` is trimmed to 140 chars |
| `text` | `text` | the agent's prose, token-by-token; the tail of the last one is the result block |
| `finish` | `reason`, `input`, `output`, `cost` | one step's token/cost totals |

Ordering is guaranteed and nothing arrives after `done`. `done` is emitted even for a failed run
(`ok: false`) and even when the run never started (a missing file or a spawn failure): those come
after an empty `verify` too, so a UI can always clear its "running" state. A `cancel`led run ends
the same way, with `stopped: true`.

The engine never writes a `cancel`led run to `logs/index.jsonl` (or a too-early `error`); only a
real end to a started run is logged.

## What "ok" means

A run is `ok: true` only when **all** of these hold:

1. the `opencode` child exited with code 0,
2. no `error` event was seen,
3. the **last** text block ends with at least one fenced block tagged `result` (the last one
   wins) that parses as JSON, and
4. its `verify` array is non-empty and every item has `pass: true`.

Otherwise `ok: false` — including "no result block at all". A UI should treat `ok` as the
verdict and the `verify` items as the explanation, and must not save state of its own.

Before that verdict, if a run ends without a `result` block the engine continues the same session
once (`opencode run --session <id>`) and asks for the block. Its events stream into the same run
(the same `run_start`/log, with steps, tools and tokens added to the totals), so the verdict
reflects both turns. The follow-up is skipped when the run was `cancel`led, when an `error` was
seen, or when no session id was captured — those runs fail as before.

## Files

Everything is under `root` (`STEPWRIGHT_ROOT`, else the engine's own folder):

| path | contents |
|---|---|
| `runbooks/` | the runbooks: `*.md`, `*.txt`, sorted by file name |
| `logs/<runbook>-<ts>.jsonl` | the raw NDJSON of one run, exactly as `opencode` emitted it (can reach hundreds of KB — grep it, don't render it whole) |
| `logs/index.jsonl` | one line per run: `{ts, runbook, model, ms, inTok, outTok, exit, verify: "3/3", ok}` — append-only, and where "vs previous run" comes from |
| `.state/<runbook>.json` | the `state` object from the last **successful** run, pretty-printed; written only for keys listed in the runbook's front-matter `state:` |
| `.state/_model.txt` | the remembered model (empty file = opencode's default) |
| `.state/_thinking.txt` | the remembered variant (empty = default) |
| `.state/_delete.txt` | `off` when finished sessions are kept (`d off`); absent or empty = delete (default) |

`ts` is the run's start time as ISO-8601 with `:` and `.` replaced by `-`
(`2026-11-29T15-21-43-123Z`), which makes it usable in a file name while `index.jsonl`'s `ts`
stays a real ISO timestamp. A row's log path can be rebuilt from the index line alone:
`logs/<runbook>-<ts turned into the same dashes>.jsonl`.

Deleting `.state/` makes runs stateless; deleting `logs/index.jsonl` only loses the delta.

`root` in the `menu` event is what the engine resolved — show it, so a user who set
`STEPWRIGHT_ROOT` can see which folder is being read.

## Deleting sessions

With `d on` (the default), after every run — stopped or not — the engine asks the OpenCode service
to delete that run's session (`DELETE /api/session/<id>`), so it does not stay in the OpenCode
store at all. The id comes from the run's own NDJSON events, and the run's history is already in
`logs/`. `d off` keeps the session (useful while debugging). The `--archived` flag `opencode run`
advertises does **not** set the archive bit, and an archived session still occupies the store, which
is why the engine deletes instead.

## Two contracts to keep in mind

- **The state written is the agent's, not yours.** The engine reads the previous
  `.state/<runbook>.json` and inlines it into the next prompt; a UI must not edit it behind the
  engine's back while a run is in flight (the app's state editor writes the file between runs,
  which is safe).
- **Secrets live in the runbook and the log.** A runbook can contain a webhook URL or a token,
  and both the prompt and the raw log will contain it. Never print a log without meaning to, and
  never commit `logs/` or `.state/`.

A working consumer of all of this is `src/main.rs` (the app): `menu` → drawer, `block` → cards,
`verify` → the check card, `done` → the summary card, `logs/index.jsonl` → the recent-runs list.
