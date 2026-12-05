#!/usr/bin/env node
// Runbook runner: run a runbook (runbooks/*.txt|*.md, or an explicit path) with
// the opencode CLI, render each agent step/tool as a live block, force a trailing
// result block (verify + state), log the run, and report time/tokens against the
// previous run of the same runbook.
//
// Runbook format: optional front-matter between --- lines, with `model:` and
// `state:` (comma-separated keys). Everything after it is prose the agent follows.
// shortcut: front-matter is a flat `key: value` parser, not YAML. Upgrade if a
//   runbook needs nesting or arrays in front-matter.
import { spawn, spawnSync } from "node:child_process";
import { readdirSync, readFileSync, writeFileSync, mkdirSync, existsSync, createWriteStream, appendFileSync } from "node:fs";
import { join, basename, extname, dirname, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createInterface } from "node:readline";

// The folder holding runbooks/, logs/ and .state/. STEPWRIGHT_ROOT lets a GUI host the engine
// outside this file's folder (the app keeps the engine in engine/ but the runbooks beside it).
const ROOT = resolve(process.env.STEPWRIGHT_ROOT || dirname(fileURLToPath(import.meta.url)));
const RUNBOOK_DIR = join(ROOT, "runbooks");
const LOG_DIR = join(ROOT, "logs");
const STATE_DIR = join(ROOT, ".state");
const MODEL_FILE = join(STATE_DIR, "_model.txt"); // remembered model; empty = opencode default
const THINK_FILE = join(STATE_DIR, "_thinking.txt"); // remembered variant (low/medium/high); empty = default
const INDEX_FILE = join(LOG_DIR, "index.jsonl");  // one line per run (the efficiency metric)
const EXTS = [".txt", ".md"];

// --ui: stdout carries one NDJSON event per line for a GUI (PLAN-app.md §2);
// human-readable output moves to stderr so it cannot corrupt the stream.
const UI = process.argv.includes("--ui");
const emit = (type, data = {}) => { if (UI) process.stdout.write(JSON.stringify({ type, ...data }) + "\n"); };
if (UI) console.log = (...a) => process.stderr.write(a.join(" ") + "\n");

const c = (code) => (process.stdout.isTTY ? `\x1b[${code}m` : "");
const DIM = c(2), BOLD = c(1), CYAN = c(36), GREEN = c(32), RED = c(31), YELLOW = c(33), RESET = c(0);

const rl = createInterface({ input: process.stdin, output: UI ? process.stderr : process.stdout });
let closed = false;
rl.on("close", () => { closed = true; if (activeChild) cancelRun(); });
let askId = 0;

// Stop: `cancel` on stdin (or stdin closing, i.e. the app died) kills the running child's whole
// process tree — a plain child.kill() leaves the `opencode` grandchild running on Windows.
let activeChild = null;
let cancelled = false;
function killTree(child) {
  if (!child || !child.pid) return;
  if (process.platform === "win32") spawnSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], { stdio: "ignore" });
  else { try { child.kill("SIGKILL"); } catch { /* already gone */ } }
}
function cancelRun() { cancelled = true; killTree(activeChild); }
const ask = (q) => {
  if (closed) return Promise.resolve(null);
  emit("ask", { id: ++askId, prompt: q });
  return new Promise((res) => rl.question(q, res));
};

// During a run no question is pending, so readline emits `line`: `cancel` stops the run. Menu
// answers arrive through `ask`'s question callback instead, so they never reach here.
rl.on("line", (line) => {
  if (line.trim().toLowerCase() === "cancel" && activeChild) cancelRun();
});

function runbooks() {
  if (!existsSync(RUNBOOK_DIR)) return [];
  // README.md documents the folder, not a runbook: pressing Run on it would send the docs to the
  // model as a prompt and end in "no result block".
  return readdirSync(RUNBOOK_DIR)
    .filter((f) => EXTS.includes(extname(f).toLowerCase()) && !/^readme\./i.test(f))
    .sort();
}

// --- front-matter + state ------------------------------------------------
function parseRunbook(path) {
  const raw = readFileSync(path, "utf8").replace(/^\uFEFF/, "");
  const m = raw.match(/^---\s*\r?\n([\s\S]*?)\r?\n---\s*\r?\n?/);
  const meta = {};
  if (m) {
    for (const line of m[1].split(/\r?\n/)) {
      const i = line.indexOf(":");
      if (i > 0) meta[line.slice(0, i).trim().toLowerCase()] = line.slice(i + 1).trim();
    }
  }
  return {
    body: (m ? raw.slice(m[0].length) : raw).trim(),
    model: meta.model || "",
    stateKeys: (meta.state || "").split(",").map((s) => s.trim()).filter(Boolean),
  };
}
const stateFileFor = (base) => join(STATE_DIR, base + ".json");
function loadState(base) {
  const f = stateFileFor(base);
  if (!existsSync(f)) return null;
  try { return JSON.parse(readFileSync(f, "utf8")); } catch { return null; }
}

// --- model picker ---------------------------------------------------------
let currentModel = "";
let currentThinking = "";
let modelCache = null;
const loadModel = () => (existsSync(MODEL_FILE) ? readFileSync(MODEL_FILE, "utf8").trim() : "");
function saveModel(m) { mkdirSync(STATE_DIR, { recursive: true }); writeFileSync(MODEL_FILE, m ? m + "\n" : ""); }
function listModels() {
  if (!modelCache) {
    const out = spawnSync("opencode", ["models"], { shell: true, encoding: "utf8" });
    modelCache = (out.stdout || "").split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  }
  return modelCache;
}
async function pickModel(current) {
  const models = listModels();
  if (!models.length) { console.log(`${RED}opencode models returned nothing${RESET}`); return current; }
  const filter = ((await ask(`Filter models (Enter = list all, type "default" to clear) [${current || "default"}]: `)) ?? "").trim().toLowerCase();
  if (filter === "default") { saveModel(""); return ""; }
  const matches = filter ? models.filter((m) => m.toLowerCase().includes(filter)) : models;
  if (!matches.length) { console.log(`${RED}no model matches "${filter}"${RESET}`); return current; }
  const shown = matches.slice(0, 40);
  shown.forEach((m, i) => console.log(`  ${CYAN}${i + 1}${RESET}) ${m}`));
  if (matches.length > shown.length) console.log(`  ${DIM}…and ${matches.length - shown.length} more — narrow the filter${RESET}`);
  const ans = ((await ask("Pick a number (Enter = cancel): ")) ?? "").trim();
  if (!ans) return current;
  const n = Number(ans);
  const chosen = (Number.isInteger(n) && n >= 1 && n <= shown.length) ? shown[n - 1] : matches.find((m) => m.toLowerCase() === ans.toLowerCase());
  if (!chosen || chosen.includes('"')) { console.log(`${RED}invalid choice${RESET}`); return current; }
  saveModel(chosen);
  console.log(`${GREEN}model → ${chosen}${RESET}`);
  return chosen;
}

// --- thinking level (model variant) --------------------------------------
// How hard the model "thinks": opencode exposes these as model variants
// (low/medium/high, sometimes max). Stored separately from the model id.
const loadThinking = () => (existsSync(THINK_FILE) ? readFileSync(THINK_FILE, "utf8").trim() : "");
function saveThinking(v) { mkdirSync(STATE_DIR, { recursive: true }); writeFileSync(THINK_FILE, v ? v + "\n" : ""); }

// --- delete finished sessions --------------------------------------------
// `--archived` on `opencode run` does nothing, and an archived session still sits in the OpenCode
// store for good, so the only way a scripted run does not pile up there is to delete its session.
// On by default: the run's own history is already in logs/. The id comes from the run's NDJSON.
const DELETE_FILE = join(STATE_DIR, "_delete.txt");
let currentDelete = true;
const loadDelete = () => !existsSync(DELETE_FILE) || readFileSync(DELETE_FILE, "utf8").trim() !== "off";
function saveDelete(on) { mkdirSync(STATE_DIR, { recursive: true }); writeFileSync(DELETE_FILE, on ? "" : "off\n"); }
function deleteSession(id) {
  spawnSync("opencode", ["api", "DELETE", `/api/session/${id}`], { shell: true, stdio: "ignore" });
}
const variantCache = new Map(); // one `opencode api` spawn per model, not per menu
function modelVariants(model) {
  if (!model) return [];
  if (variantCache.has(model)) return variantCache.get(model);
  const i = model.indexOf("/");
  if (i < 0) { variantCache.set(model, []); return []; }
  const providerID = model.slice(0, i), id = model.slice(i + 1);
  const out = spawnSync("opencode", ["api", "GET", "/api/model"], { shell: true, encoding: "utf8" });
  let variants = [];
  try {
    const j = JSON.parse(out.stdout);
    const arr = Array.isArray(j) ? j : (j.data || j.models || []);
    const hit = arr.find((m) => m.providerID === providerID && m.id === id);
    variants = hit ? (hit.variants || []).map((v) => v.id) : [];
  } catch { variants = []; }
  variantCache.set(model, variants);
  return variants;
}

// UI-only setters (PLAN-app.md M3): the app sends `m <model>` / `t <level>` as one line, so it
// never has to replay the picker's filter-then-number asks. Returns null if the value is unknown.
function setModelLine(v) {
  const m = v === "default" ? "" : v;
  if (m && !listModels().includes(m)) return null;
  saveModel(m);
  return m;
}
function setThinkingLine(v) {
  const t = v === "default" ? "" : v;
  if (t && !modelVariants(currentModel).includes(t)) return null;
  saveThinking(t);
  return t;
}
async function pickThinking(current) {
  if (!currentModel) { console.log(`${RED}pick a model first (m)${RESET}`); return current; }
  const variants = modelVariants(currentModel);
  if (!variants.length) { console.log(`${RED}${currentModel} has no thinking levels${RESET}`); return current; }
  console.log(`${DIM}thinking levels for ${currentModel}${RESET}`);
  console.log(`  ${CYAN}0${RESET}) default${!current ? `${GREEN} *${RESET}` : ""}`);
  variants.forEach((v, i) => console.log(`  ${CYAN}${i + 1}${RESET}) ${v}${v === current ? `${GREEN} *${RESET}` : ""}`));
  const ans = ((await ask("Pick a level (Enter = keep current): ")) ?? "").trim();
  if (!ans) return current;
  const n = Number(ans);
  const chosen = n === 0 ? "" : variants[n - 1];
  if (chosen === undefined) { console.log(`${RED}invalid choice${RESET}`); return current; }
  saveThinking(chosen);
  console.log(`${GREEN}thinking → ${chosen || "default"}${RESET}`);
  return chosen;
}

// --- menu -----------------------------------------------------------------
async function pick() {
  const books = runbooks();
  emit("menu", { runbooks: books, model: currentModel, thinking: currentThinking, root: ROOT, delete: currentDelete,
    ...(UI ? { models: listModels(), variants: modelVariants(currentModel) } : {}) });
  if (!books.length) { console.log(`No runbooks in ${RUNBOOK_DIR} (*${EXTS.join(", *")}).`); return null; }
  console.log(`\n${BOLD}Runbooks${RESET} ${DIM}${RUNBOOK_DIR}${RESET}`);
  books.forEach((b, i) => console.log(`  ${CYAN}${i + 1}${RESET}) ${b}`));
  console.log(`  ${CYAN}m${RESET}) model  ${DIM}${currentModel || "default"}${RESET}`);
  console.log(`  ${CYAN}t${RESET}) thinking  ${DIM}${currentThinking || "default"}${RESET}`);
  const ans = ((await ask(`\nPick a number (or filename), ${BOLD}m${RESET} model, ${BOLD}t${RESET} thinking, ${BOLD}q${RESET} to quit: `)) ?? "").trim();
  if (!ans || ans.toLowerCase() === "q") return null;
  if (ans.toLowerCase() === "r") return false;                 // reload: re-scan and re-emit the menu
  if (ans.toLowerCase() === "m") { currentModel = await pickModel(currentModel); return false; }
  if (ans.toLowerCase() === "t") { currentThinking = await pickThinking(currentThinking); return false; }
  if (UI && ans.toLowerCase().startsWith("m ")) {
    const m = setModelLine(ans.slice(2).trim());
    if (m === null) { console.log(`${RED}unknown model${RESET}`); emit("error", { message: `unknown model: ${ans.slice(2).trim()}` }); }
    else currentModel = m;
    return false;
  }
  if (UI && ans.toLowerCase().startsWith("t ")) {
    const t = setThinkingLine(ans.slice(2).trim());
    if (t === null) { console.log(`${RED}unknown thinking level${RESET}`); emit("error", { message: `unknown thinking level: ${ans.slice(2).trim()}` }); }
    else currentThinking = t;
    return false;
  }
  if (UI && (ans.toLowerCase() === "d on" || ans.toLowerCase() === "d off")) {
    currentDelete = ans.toLowerCase() === "d on";
    saveDelete(currentDelete);
    return false;
  }
  const n = Number(ans);
  if (Number.isInteger(n) && n >= 1 && n <= books.length) return join(RUNBOOK_DIR, books[n - 1]);
  const named = books.find((b) => b.toLowerCase() === ans.toLowerCase());
  if (named) return join(RUNBOOK_DIR, named);
  if (existsSync(ans)) return ans;                       // explicit path also allowed
  console.log(`${RED}not found: ${ans}${RESET}`);
  return false;
}

// --- run ------------------------------------------------------------------
const short = (v) => {
  let s; try { s = typeof v === "string" ? v : JSON.stringify(v); } catch { s = String(v); }
  s = (s || "").replace(/\s+/g, " ").trim();
  return s.length > 140 ? s.slice(0, 137) + "..." : s;
};

// Models drift on the result schema (a 2026-12-05 run returned action/result/evidence instead of
// item/pass/note, and "skipped" for a step the runbook says to skip) — accepting the aliases keeps
// a finished run from being judged failed on field names alone.
// shortcut: a step marked skipped counts as pass, so a run that skipped real work can pass —
//   tighten if a skipped step ever hides a failure.
function normalizeResult(r) {
  if (!r || typeof r !== "object" || !Array.isArray(r.verify)) return r;
  const good = /^(pass|passed|ok|done|complete|completed|skipped|skip|n\/?a|not[ -]applicable|true|yes)$/i;
  r.verify = r.verify.map((v) => {
    const o = v && typeof v === "object" ? v : {};
    const raw = o.pass !== undefined ? o.pass : o.result !== undefined ? o.result : o.status;
    return {
      item: o.item || o.action || o.step || o.name || "(unnamed)",
      pass: typeof raw === "boolean" ? raw : good.test(String(raw ?? "")),
      note: o.note || o.evidence || o.message || "",
    };
  });
  return r;
}

function parseResult(text) {
  const re = /```result\s*\r?\n([\s\S]*?)```/g;
  let m, last = null;
  while ((m = re.exec(text))) last = m[1];
  if (!last) return null;
  try { return normalizeResult(JSON.parse(last)); } catch { return null; }
}

function lastRun(base) {
  if (!existsSync(INDEX_FILE)) return null;
  const lines = readFileSync(INDEX_FILE, "utf8").trim().split(/\r?\n/);
  for (let i = lines.length - 1; i >= 0; i--) {
    try { const e = JSON.parse(lines[i]); if (e.runbook === base) return e; } catch { /* skip */ }
  }
  return null;
}
const pct = (now, old) => (!old ? "n/a" : `${now - old >= 0 ? "+" : ""}${(((now - old) / old) * 100).toFixed(0)}%`);

// A run that never started still ends like one: verify (empty) then done, so a UI clears "running".
function fail(message) {
  console.log(`\n${RED}✗ ${message}${RESET}`);
  emit("error", { message });
  emit("verify", { items: [] });
  emit("done", { ok: false, stopped: false, ms: 0, inTok: 0, outTok: 0, cost: 0, delta: null });
}

function runRunbook(file, stickyModel, stickyThinking) {
  return new Promise((resolve) => {
    const base = basename(file, extname(file));
    const label = file.startsWith(ROOT) ? relative(ROOT, file) : file;
    mkdirSync(LOG_DIR, { recursive: true });
    mkdirSync(STATE_DIR, { recursive: true });

    let rb;
    try { rb = parseRunbook(file); } catch (err) { fail(`cannot read ${file}: ${err.message}`); return resolve(); }
    const model = rb.model || stickyModel;
    const modelArg = model && stickyThinking && !model.includes("#") ? `${model}#${stickyThinking}` : model;
    const prevState = loadState(base);
    const prevRun = lastRun(base);

    // Inline the runbook body so the agent does not spend a step reading the file.
    let prompt =
      `Read the runbook below and follow every step in order to completion; use the browser tools (browse MCP) where it needs a browser, then report the result.\n\n` +
      `=== RUNBOOK (${label}) ===\n${rb.body}`;
    if (prevState) prompt += `\n\n=== PREVIOUS STATE (last successful run; skip already-done work, verify before trusting) ===\n${JSON.stringify(prevState)}`;
    const example = { verify: [{ item: "<required action or section>", pass: true, note: "<evidence you checked>" }] };
    if (rb.stateKeys.length) example.state = Object.fromEntries(rb.stateKeys.map((k) => [k, null]));
    prompt += `\n\nWhen you have finished, end your reply with exactly ONE fenced block tagged "result" and nothing after it:\n` +
      "```result\n" + JSON.stringify(example) + "\n```\n" +
      'In "verify", list EVERY required action/section from the runbook as {"item": "<what>", "pass": true/false, "note": "<evidence you checked>"}; a step the runbook says to skip (nothing to post, no change, not applicable) is pass true with a note saying so.' +
      (rb.stateKeys.length
        ? ` In "state", return ONLY these keys with their new values: ${rb.stateKeys.join(", ")}.`
        : ' Omit "state".');

    // One instant, two forms: the index `ts` is the raw ISO, the log name is the same with `[:.]`
    // turned into `-`, so a history row's log path can be rebuilt from the index line alone.
    const startedAt = new Date().toISOString();
    const ts = startedAt.replace(/[:.]/g, "-");
    const jsonl = createWriteStream(join(LOG_DIR, `${base}-${ts}.jsonl`));
    emit("run_start", { runbook: label, model: modelArg || "default", log: join(LOG_DIR, `${base}-${ts}.jsonl`) });

    console.log(`\n${BOLD}${CYAN}▶ ${label}${RESET} ${DIM}${modelArg || "default model"}${prevState ? " · state" : ""}${RESET}`);

    // shell:true launches the npm .cmd/.ps1 shim on Windows; the prompt goes over
    // stdin, and model ids can contain a space so quote them.
    const args = ["run", "--auto", "--format", "json", "--title", base];
    if (modelArg) args.push("--model", `"${modelArg}"`);

    const started = Date.now();
    let buf = "", step = 0, tools = 0, inTok = 0, outTok = 0, cost = 0, lastText = "", errors = 0, sessionId = "";
    const seen = new Set();

    function handle(line) {
      let ev;
      try { ev = JSON.parse(line); } catch { console.log(`${DIM}${line}${RESET}`); return; }
      const p = ev.part || {};
      if (ev.sessionID) sessionId = ev.sessionID;
      if (ev.type === "step_start") {
        console.log(`\n${BOLD}▸ step ${++step}${RESET}`);
        emit("block", { kind: "step", n: step });
      } else if (ev.type === "tool_use") {
        const key = p.partID || p.id || JSON.stringify(p).slice(0, 40);
        if (!seen.has(key)) {
          seen.add(key); tools++;
          console.log(`  ${YELLOW}$${RESET} ${BOLD}${p.tool || "tool"}${RESET} ${DIM}${short(p.state && p.state.input)}${RESET}`);
          emit("block", { kind: "tool", tool: p.tool || "tool", input: short(p.state && p.state.input) });
        }
      } else if (ev.type === "text") {
        if (p.text) { lastText = p.text; console.log(`  ${p.text}`); emit("block", { kind: "text", text: p.text }); }
      } else if (ev.type === "step_finish") {
        const t = p.tokens || {};
        inTok += t.input || 0; outTok += t.output || 0; cost += p.cost || 0;
        console.log(`  ${DIM}└ ${p.reason || "done"} · ${t.input || 0}/${t.output || 0} tok · $${(p.cost || 0).toFixed(4)}${RESET}`);
        emit("block", { kind: "finish", reason: p.reason || "done", input: t.input || 0, output: t.output || 0, cost: p.cost || 0 });
      } else if (ev.type === "error" || p.type === "error") {
        errors++; console.log(`  ${RED}! ${short(ev.error || p.error || line)}${RESET}`);
        emit("error", { message: short(ev.error || p.error || line) });
      }
    }

    // Stream a child's JSON lines into this run's state and log.
    const pump = (proc) => {
      proc.stdout.on("data", (chunk) => {
        buf += chunk.toString();
        let i;
        while ((i = buf.indexOf("\n")) >= 0) {
          const line = buf.slice(0, i); buf = buf.slice(i + 1);
          if (!line.trim()) continue;
          jsonl.write(line + "\n");
          handle(line);
        }
      });
      proc.stderr.on("data", (chunk) => process.stderr.write(`${DIM}${chunk}${RESET}`));
    };
    // One more `opencode run` streaming into the same state; resolves with its exit code.
    const again = (extra, input) => new Promise((res) => {
      const c2 = spawn("opencode", args.concat(extra), { cwd: ROOT, shell: true });
      activeChild = c2;
      pump(c2);
      c2.on("error", () => { activeChild = null; res(-1); });
      c2.on("close", (n) => { activeChild = null; res(n); });
      c2.stdin.write(input);
      c2.stdin.end();
    });

    cancelled = false;
    const child = spawn("opencode", args, { cwd: ROOT, shell: true });
    activeChild = child;
    pump(child);
    child.stdin.write(prompt);
    child.stdin.end();
    child.on("error", (err) => { jsonl.end(); activeChild = null; fail(`cannot start opencode: ${err.message}`); resolve(); });

    child.on("close", async (code) => {
      activeChild = null;

      // The prompt demands a trailing `result` block, but a long run can compact that instruction
      // away and finish without one. Ask the same session once more instead of failing a run that
      // did the work; if the block is still missing the run fails exactly as before.
      let res = parseResult(lastText);
      if (!cancelled && !errors && !(res && Array.isArray(res.verify) && res.verify.length) && sessionId) {
        console.log(`${DIM}no result block — asking the session for it${RESET}`);
        lastText = "";
        // `args` already carries `--model`, so the follow-up must not add it again: opencode
        // rejects a repeated flag ("Expected: at most 1 value") and the run would fail.
        code = await again(
          ["--session", sessionId],
          'Your reply did not end with the required ```result block. Reply now with ONLY that fenced "result" block (verify, and state if asked), nothing before or after it.',
        );
        res = parseResult(lastText);
      }

      jsonl.end();
      const ms = Date.now() - started;

      // Mandatory verification: the result block decides "correct".
      const verify = res && Array.isArray(res.verify) ? res.verify : [];
      const vPass = verify.filter((x) => x && x.pass).length;
      emit("verify", { items: verify.map((x) => ({ item: (x && x.item) || "(unnamed)", pass: !!(x && x.pass), note: (x && x.note) || "" })) });

      // Delete the session this run created, so it does not pile up in the OpenCode store.
      if (currentDelete && sessionId) deleteSession(sessionId);

      if (cancelled) {
        console.log(`\n${YELLOW}■ stopped${RESET} ${DIM}after ${(ms / 1000).toFixed(1)}s · ${step} steps · ${tools} tools · not logged${RESET}`);
        emit("done", { ok: false, stopped: true, ms, inTok, outTok, cost, delta: null });
        resolve();
        return;
      }

      if (verify.length) {
        console.log(`\n${BOLD}verify${RESET} ${vPass === verify.length ? GREEN : RED}${vPass}/${verify.length} pass${RESET}`);
        verify.forEach((x) => console.log(`  ${x && x.pass ? GREEN + "✓" : RED + "✗"}${RESET} ${x && x.item ? x.item : "(unnamed)"}${x && x.note ? ` ${DIM}— ${short(x.note)}${RESET}` : ""}`));
      } else {
        console.log(`\n${YELLOW}! no result block — run not verified${RESET}`);
      }
      const ok = code === 0 && errors === 0 && verify.length > 0 && vPass === verify.length;

      if (ok && res.state && rb.stateKeys.length) {
        writeFileSync(stateFileFor(base), JSON.stringify(res.state, null, 2) + "\n");
        console.log(`${DIM}state saved → .state/${base}.json${RESET}`);
      }

      console.log(`\n${ok ? GREEN + "✓ done" : RED + "✗ failed"}${RESET} ${DIM}exit ${code} · ${step} steps · ${tools} tools · ${inTok}/${outTok} tok · $${cost.toFixed(4)} · ${(ms / 1000).toFixed(1)}s${RESET}`);
      if (prevRun) console.log(`${DIM}vs previous run: ${pct(ms, prevRun.ms)} time · ${pct(inTok + outTok, prevRun.inTok + prevRun.outTok)} tokens${RESET}`);
      console.log(`${DIM}log: logs/${base}-${ts}.jsonl${RESET}`);

      appendFileSync(INDEX_FILE, JSON.stringify({ ts: startedAt, runbook: base, model: modelArg || "default", ms, inTok, outTok, exit: code, verify: `${vPass}/${verify.length}`, ok }) + "\n");
      emit("done", { ok, stopped: false, ms, inTok, outTok, cost, delta: prevRun ? { time: pct(ms, prevRun.ms), tokens: pct(inTok + outTok, prevRun.inTok + prevRun.outTok) } : null });
      resolve();
    });
  });
}

async function main() {
  console.log(`${DIM}opencode runbook runner${RESET}`);
  currentModel = loadModel();
  currentThinking = loadThinking();
  currentDelete = loadDelete();
  const arg = process.argv.slice(2).find((a) => !a.startsWith("--"));
  if (arg) {
    if (!existsSync(arg)) { console.log(`${RED}file not found: ${arg}${RESET}`); emit("error", { message: `file not found: ${arg}` }); rl.close(); return; }
    await runRunbook(arg, currentModel, currentThinking);
    rl.close();
    return;
  }
  mkdirSync(RUNBOOK_DIR, { recursive: true });
  for (;;) {
    const file = await pick();
    if (file === null) break;
    if (file === false) continue;
    await runRunbook(file, currentModel, currentThinking);
  }
  rl.close();
}

main();
