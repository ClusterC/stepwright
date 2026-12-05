# Writing a runbook

A runbook is a text file in prose that an agent follows from top to bottom. It is not a script
and not a DSL: describe the job, then list the checks that prove it was done.

Files live in `runbooks/` and must end in `.md` or `.txt`. The menu lists every such file, so
`*_`-prefixed names are just a convention for "keep this one for testing".

## Front-matter (optional)

```
---
model: provider/model-id
state: key1, key2
---
```

Between the first `---` lines, `key: value` — flat only, **not YAML** (no nesting, no lists; a
nested value is not parsed). Both keys are optional.

| key | meaning |
|---|---|
| `model:` | model for this runbook, overriding the one picked in the app. The remembered thinking level is appended as `provider/id#high`, unless this value already has a `#`. |
| `state:` | comma-separated keys whose values are saved after a successful run and fed back on the next one. Omit it and nothing is remembered. |

## The `result` contract

This is the whole point: a run only counts as **done** when the agent's last message ends with
exactly one fenced block tagged `result`, and nothing after it:

````markdown
```result
{
  "verify": [
    { "item": "read woke.cmd in the project root", "pass": true, "note": "printed its 4 lines" },
    { "item": "run node --version", "pass": true, "note": "v22.17.0" }
  ],
  "state": { "lastCheck": "v22.17.0" }
}
```
````

- `verify` must be non-empty and **every** item `pass: true`; `note` is the evidence the agent
  actually checked (it shows up under the checkmark).
- One `item` per required action or section of your runbook. If you wrote 6 steps, there are 6
  items.
- `state` appears only when the front-matter has `state:`. It must contain **only** those keys.
- Use `pass: false` honestly. A failing check is the feature; it fails the run and saves nothing.
- A step your runbook tells the run to skip (nothing to post, no change, not applicable) is still
  `pass: true` with a `note` saying so. Mark a step `pass: true` when it was done or correctly not
  needed; `pass: false` means something could not be done or checked.

A run is marked done only if the process exited 0 **and** no `error` event arrived **and** the
verify list is non-empty and fully passing. Otherwise the app shows `! failed`, the drawer still
lists the attempt, but `.state\<runbook>.json` is left alone.

## What the agent sees

- Your prose, inlined, plus the line `=== RUNBOOK (<name>) ===`.
- The previous successful `state` (if any) as JSON, with the instruction to verify it before
  trusting it.
- A reminder to end with the `result` block, and the exact shape expected — including which
  state keys to return.
- `cwd` = the app's root folder (the one holding `runbooks\`), **not** the runbook's own folder.
  So `runbooks/notes.txt` is `runbooks\notes.txt` from inside the agent. Use paths relative to
  the root, and the runbook need not tell the agent to read itself.

## Practical advice

- **Say what tool to use.** "Run `node --version` with the shell tool" beats "check node's
  version" — the agent has shell, file, browser and search tools.
- **Make steps checkable.** One sentence per step, each one something you can verify.
- **Keep side effects explicit and at the end.** A runbook that posts a message should say so in
  the first line, in capitals, and be run by hand.
- **Browser steps** need the browse MCP wired into your opencode setup; say which page and what
  to read.
- **Idempotence.** With `state:` the agent is told to skip work already done, so repeated runs of
  the same runbook stay cheap.
- **Encoding:** UTF-8, LF line endings, no BOM. The engine strips a BOM if you have one.

## Examples in this repo

| file | shows |
|---|---|
| [`example-shell.example.md`](example-shell.example.md) | shell-only steps, `state:` carried between runs, no external side effects |
| [`example-browser.example.md`](example-browser.example.md) | a browser-only runbook that reads one public page and reports it |

Both are safe to run: they read files, run `node --version`, and fetch one public example page.
Nothing is posted, uploaded or deleted.
