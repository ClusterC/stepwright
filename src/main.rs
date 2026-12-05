//! stepwright: a phone-shaped (390×844) desktop window that runs the runbooks in `runbooks/`
//! through the Node engine (`engine/runner.mjs --ui`) and draws its NDJSON events as cards.
//! PLAN-app.md M2. `cargo run` opens the window; `-- --snap out.png` renders it headless at the
//! same size. The engine sits in `engine/` beside the app and reads runbooks/logs/.state from that
//! folder unless `STEPWRIGHT_ROOT` points somewhere else, so the app can drive a runbook folder
//! kept out of this repo.

// Deny, not forbid: one helper (`apply_native_bar`) needs a Win32 call, and `forbid` cannot be
// lifted for it. Everywhere else unsafe stays an error.
#![deny(unsafe_code)]
// A release build is a windowed app: without this Windows hands it a console window at every
// launch. Debug builds keep the console, so `cargo run` still shows stdout.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{OnceLock, atomic::{AtomicU8, Ordering}};

use rune::{
    AppSpec, Cx, El, ScrollSpec, TextEdit, Tx, Waker, WindowHandle, WindowOptions, col, row, text,
};
use rune_kit::shell::{
    PaneState, Sidebar, SidebarHeader, SidebarPeek, SidebarRow, SplitView, Toolbar,
};
use rune_kit::{
    Badge, Button, Card, Combobox, ComboboxOption, ComboboxState, ControlSize, IconButton,
    IconButtonVariant, Kit, Markdown, SegmentedControl, Switch, TextArea,
};
use rune_theme_opencode as theme;
use serde_json::Value;

/// The window is a phone: 390×844 points, not resizable (PLAN-app.md §3.1).
const SIZE: (f32, f32) = (390.0, 844.0);
/// Rows kept in the stream.
/// shortcut: a fixed cap, not virtual rows — variable-height cards can't use `El::virtual_rows`;
/// fold old steps (or measure rows) once a run streams more than this.
const MAX_BLOCKS: usize = 200;
/// Lines of `logs/*.jsonl` the raw view shows, newest last.
const MAX_LOG_LINES: usize = 300;
/// Past runs the drawer lists (from `logs/index.jsonl`, newest first).
const MAX_HISTORY: usize = 20;

enum Block {
    Step(usize),
    Tool { tool: String, input: String },
    Text(String),
    Finish { reason: String, input: u64, output: u64, cost: f64 },
}

struct Verify {
    item: String,
    pass: bool,
    note: String,
}

struct Summary {
    ok: bool,
    /// The run was stopped by the user, not run to completion; the card reads "stopped".
    stopped: bool,
    ms: u64,
    in_tok: u64,
    out_tok: u64,
    cost: f64,
    delta: Option<(String, String)>,
}

/// M4: one line of `logs/index.jsonl` — what the drawer's "recent runs" list shows. `log` is the
/// path of that run's NDJSON file, rebuilt from the engine's `<base>-<ts>.jsonl` naming.
struct Hist {
    runbook: String,
    ok: bool,
    verify: String,
    ms: u64,
    in_tok: u64,
    out_tok: u64,
    at: String,
    log: String,
}

/// The engine process and the events its reader thread sends.
struct Engine {
    stdin: ChildStdin,
    rx: Receiver<Value>,
}

struct App {
    sidebar: PaneState,
    runbooks: Vec<String>,
    root: String,
    /// The chosen runbook's file name (not its index), so a reload that reorders the list keeps it.
    selected: Option<String>,
    model: String,
    thinking: String,
    /// Delete each finished run's OpenCode session so it does not pile up in the session list.
    delete: bool,
    blocks: Vec<Block>,
    verify: Vec<Verify>,
    summary: Option<Summary>,
    error: Option<String>,
    log: Option<String>,
    raw_text: Option<String>,
    raw: bool,
    running: bool,
    /// A Stop tap armed but not confirmed: the clock time it lapses (`poll` disarms it).
    stop_due: Option<f64>,
    /// `cancel` sent, waiting for `done`.
    stopping: bool,
    engine: Option<Engine>,
    /// M3: the model/thinking picker screen and what the engine said the choices are.
    settings: bool,
    models: Vec<String>,
    variants: Vec<String>,
    combo: ComboboxState,
    /// M4: the `.state/<runbook>.json` editor (its own screen, like settings) and the drawer's
    /// list of past runs.
    state_view: bool,
    state_edit: TextEdit,
    state_msg: Option<String>,
    history: Vec<Hist>,
    /// Appearance override from the settings screen; `None` follows the OS.
    dark: Option<bool>,
}

fn init() -> App {
    App {
        sidebar: PaneState::new(320.0).range(240.0, 360.0).collapsed(),
        runbooks: Vec::new(),
        root: String::new(),
        selected: None,
        model: String::new(),
        thinking: String::new(),
        delete: true,
        blocks: Vec::new(),
        verify: Vec::new(),
        summary: None,
        error: None,
        log: None,
        raw_text: None,
        raw: false,
        running: false,
        stop_due: None,
        stopping: false,
        engine: None,
        settings: false,
        models: Vec::new(),
        variants: Vec::new(),
        combo: ComboboxState::default(),
        state_view: false,
        state_edit: TextEdit::default(),
        state_msg: None,
        history: Vec::new(),
        dark: load_appearance(),
    }
}

// --- engine ----------------------------------------------------------------

/// The folder the app runs from: the one beside the .exe when packaged (`stepwright.exe` next to
/// `engine/runner.mjs`), else the source tree — a dev build sits in `target/debug`, which has no
/// `engine/` of its own (PLAN-app.md M5).
fn app_dir() -> PathBuf {
    if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        if d.join("engine/runner.mjs").is_file() {
            return d;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The folder holding `runbooks/`, `logs/` and `.state/` — what the engine runs in, so
/// `STEPWRIGHT_ROOT` wins over `app_dir` (as in `spawn_engine`).
fn root_dir() -> PathBuf {
    std::env::var_os("STEPWRIGHT_ROOT").map(PathBuf::from).unwrap_or_else(app_dir)
}

/// The remembered appearance, beside the engine's own `.state/_model.txt` so it travels with the
/// runbook folder: `system` | `light` | `dark`.
fn appearance_file() -> PathBuf {
    root_dir().join(".state/_appearance.txt")
}

/// `None` follows the OS — no file yet, or one we don't recognise.
fn load_appearance() -> Option<bool> {
    match std::fs::read_to_string(appearance_file()).ok()?.trim() {
        "dark" => Some(true),
        "light" => Some(false),
        _ => None,
    }
}

/// A choice that cannot be written is not worth a dialog: the next launch just follows the OS.
fn save_appearance(dark: Option<bool>) {
    let path = appearance_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, match dark {
        Some(true) => "dark\n",
        Some(false) => "light\n",
        None => "system\n",
    });
}

/// The window Rune hands `on_window`. The handle outlives host recreation (Rune refreshes it), so
/// keeping the first one is enough for a single-window app.
static WINDOW: OnceLock<WindowHandle> = OnceLock::new();
/// What `sync_native_bar` last pushed to DWM: 0 nothing yet, 1 light, 2 dark. Reset on every
/// native window creation, when DWM's own state starts over.
static NATIVE_DARK: AtomicU8 = AtomicU8::new(0);

// The Win32 calls, gated to Windows so the link line stays clean elsewhere.
#[cfg(target_os = "windows")]
#[link(name = "dwmapi")]
#[allow(unsafe_code)]
unsafe extern "system" {
    fn DwmSetWindowAttribute(hwnd: isize, attr: i32, value: *const std::ffi::c_void, size: u32) -> i32;
}

#[cfg(target_os = "windows")]
#[link(name = "user32")]
#[allow(unsafe_code)]
unsafe extern "system" {
    fn SendMessageW(hwnd: isize, msg: u32, wparam: isize, lparam: isize) -> isize;
    fn GetForegroundWindow() -> isize;
}

/// `WM_NCACTIVATE`: redraw the non-client area as active (`1`) or inactive (`0`).
#[cfg(target_os = "windows")]
const WM_NCACTIVATE: u32 = 0x0086;

/// Windows draws its own title bar from the *OS* theme, and Rune never forwards the app's
/// appearance to it (no winit `set_theme` call, no way to reach the window). DWM can, through the
/// HWND from `on_window`, so a dark app keeps a dark bar. `system` resolves to the OS value
/// upstream, which is what DWM already shows.
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn apply_native_bar(dark: bool) {
    let Some(handle) = WINDOW.get() else { return };
    let value: i32 = i32::from(dark);
    let _ = handle.with_raw_handle(|w| {
        let rune::raw_window_handle::RawWindowHandle::Win32(w) = w.as_raw() else { return };
        let hwnd = w.hwnd.get();
        unsafe {
            // `DWMWA_USE_IMMERSIVE_DARK_MODE` is 20 since Windows 10 20H1 and 19 on 1809–1909.
            if DwmSetWindowAttribute(hwnd, 20, (&raw const value).cast(), 4) < 0 {
                let _ = DwmSetWindowAttribute(hwnd, 19, (&raw const value).cast(), 4);
            }
            // A visible window keeps the caption it last drew and ignores the attribute, so bounce
            // `WM_NCACTIVATE` — Microsoft's own answer — ending on the real activation state.
            let active = if GetForegroundWindow() == hwnd { 1 } else { 0 };
            let _ = SendMessageW(hwnd, WM_NCACTIVATE, 1 - active, 0);
            let _ = SendMessageW(hwnd, WM_NCACTIVATE, active, 0);
        }
    });
}

fn sync_native_bar(dark: bool) {
    let want = if dark { 2 } else { 1 };
    if NATIVE_DARK.swap(want, Ordering::Relaxed) == want {
        return;
    }
    #[cfg(target_os = "windows")]
    apply_native_bar(dark);
    #[cfg(not(target_os = "windows"))]
    let _ = dark;
}

/// `node engine/runner.mjs --ui`, with a thread per line of its NDJSON stdout. The child holds
/// the read end of stdin, so it exits when the app drops `Engine::stdin`.
fn spawn_engine(wake: Waker) -> Option<Engine> {
    let dir = app_dir();
    let mut cmd = Command::new("node");
    cmd.args(["engine/runner.mjs", "--ui"])
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // A windowed build has no console, so a console child (node) would open one of its own;
    // CREATE_NO_WINDOW keeps it hidden behind the app.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    // Runbooks/logs/.state sit beside the app; STEPWRIGHT_ROOT (set by tests) wins.
    if std::env::var_os("STEPWRIGHT_ROOT").is_none() {
        cmd.env("STEPWRIGHT_ROOT", &dir);
    }
    let mut child = cmd.spawn().ok()?;
    let stdin = child.stdin.take()?;
    let out = child.stdout.take()?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            if tx.send(v).is_err() {
                break;
            }
            wake();
        }
        reap(child);
    });
    Some(Engine { stdin, rx })
}

fn reap(mut child: Child) {
    let _ = child.wait();
}

fn setup(s: &mut App, wake: Waker) {
    // A plain snapshot/tree render draws the scene and must not start Node. `--live` (an extra
    // arg rune hands to the app) forces the engine on, so a `--realtime --script` run can tap Run.
    if rune::is_headless() && !rune::extra_args().iter().any(|a| a == "--live") {
        return;
    }
    s.engine = spawn_engine(wake);
}

fn poll(s: &mut App, clock: f64, _: &mut Tx) -> bool {
    // A Stop tap that was never confirmed lapses when its deadline passes (armed in `arm_stop`).
    let lapsed = matches!(s.stop_due, Some(due) if clock >= due);
    if lapsed {
        s.stop_due = None;
    }
    let mut events = Vec::new();
    let mut dead = false;
    if let Some(e) = &s.engine {
        loop {
            match e.rx.try_recv() {
                Ok(v) => events.push(v),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    dead = true;
                    break;
                }
            }
        }
    }
    for v in &events {
        apply(s, v);
    }
    // The engine exited (crash, or its stdin closed): without this the last state sticks — the
    // toolbar keeps saying "Stopping…" or stays on Stop and nothing explains why.
    if dead {
        s.engine = None;
        s.running = false;
        s.stopping = false;
        s.error = Some("engine stopped (node engine/runner.mjs --ui)".to_owned());
    }
    !events.is_empty() || lapsed || dead
}

fn apply(s: &mut App, v: &Value) {
    match v["type"].as_str().unwrap_or("") {
        "menu" => {
            s.runbooks = v["runbooks"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            s.model = v["model"].as_str().unwrap_or("default").to_owned();
            s.thinking = v["thinking"].as_str().unwrap_or("default").to_owned();
            s.models = string_list(v, "models");
            s.variants = string_list(v, "variants");
            s.root = field(v, "root");
            s.delete = v["delete"].as_bool().unwrap_or(true);
            // Selection is by name: a reload that adds or reorders runbooks keeps the same runbook.
            if s.selected.as_deref().map_or(true, |n| !s.runbooks.iter().any(|r| r == n)) {
                s.selected = s.runbooks.first().cloned();
            }
            load_history(s);
        }
        "run_start" => {
            s.blocks.clear();
            s.verify.clear();
            s.summary = None;
            s.error = None;
            s.raw = false;
            s.raw_text = None;
            s.running = true;
            s.stop_due = None;
            s.stopping = false;
            s.log = v["log"].as_str().map(str::to_owned);
            s.sidebar.set_open(false);
        }
        "block" => match v["kind"].as_str().unwrap_or("") {
            "step" => push(s, Block::Step(v["n"].as_u64().unwrap_or(0) as usize)),
            "tool" => push(s, Block::Tool { tool: field(v, "tool"), input: field(v, "input") }),
            "text" => push(s, Block::Text(field(v, "text"))),
            "finish" => push(
                s,
                Block::Finish {
                    reason: field(v, "reason"),
                    input: v["input"].as_u64().unwrap_or(0),
                    output: v["output"].as_u64().unwrap_or(0),
                    cost: v["cost"].as_f64().unwrap_or(0.0),
                },
            ),
            _ => {}
        },
        "verify" => {
            s.verify = v["items"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|x| Verify {
                            item: field(x, "item"),
                            pass: x["pass"].as_bool().unwrap_or(false),
                            note: field(x, "note"),
                        })
                        .collect()
                })
                .unwrap_or_default();
        }
        "done" => {
            s.running = false;
            s.stop_due = None;
            s.stopping = false;
            s.summary = Some(Summary {
                ok: v["ok"].as_bool().unwrap_or(false),
                stopped: v["stopped"].as_bool().unwrap_or(false),
                ms: v["ms"].as_u64().unwrap_or(0),
                in_tok: v["inTok"].as_u64().unwrap_or(0),
                out_tok: v["outTok"].as_u64().unwrap_or(0),
                cost: v["cost"].as_f64().unwrap_or(0.0),
                delta: (!v["delta"].is_null()).then(|| (field(&v["delta"], "time"), field(&v["delta"], "tokens"))),
            });
            load_history(s);
        }
        "error" => {
            // Not necessarily fatal (a tool can fail mid-run and the agent recovers), so this does
            // not end the run — `done` does. A failed start emits `done` too (engine `fail`).
            s.error = Some(field(v, "message"));
        }
        _ => {}
    }
}

fn push(s: &mut App, b: Block) {
    s.blocks.push(b);
    if s.blocks.len() > MAX_BLOCKS {
        s.blocks.drain(..s.blocks.len() - MAX_BLOCKS);
    }
}

fn field(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_owned()
}

fn string_list(v: &Value, k: &str) -> Vec<String> {
    v[k].as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

/// A blank stored value reads as the engine's "default".
fn level(v: &str) -> &str {
    if v.is_empty() { "default" } else { v }
}

/// Join a path the engine handed us (Windows `\` or POSIX `/`) with a relative tail.
fn join_path(root: &str, rel: &str) -> String {
    format!("{}/{}", root.trim_end_matches(['/', '\\']), rel)
}

/// M4: read `logs/index.jsonl` (newest first) so the drawer can list past runs. A missing or
/// unreadable file just leaves the list empty.
fn load_history(s: &mut App) {
    s.history.clear();
    if s.root.is_empty() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(join_path(&s.root, "logs/index.jsonl")) else { return };
    for line in text.lines().rev() {
        if s.history.len() >= MAX_HISTORY {
            break;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let ts = field(&v, "ts");
        let runbook = field(&v, "runbook");
        // The engine names a run's log `<base>-<ts>.jsonl` with `:` and `.` in the ISO timestamp
        // turned into `-` (runner.mjs), so the path can be rebuilt from the index line alone.
        let log = join_path(&s.root, &format!("logs/{}-{}.jsonl", runbook, ts.replace([':', '.'], "-")));
        s.history.push(Hist {
            ok: v["ok"].as_bool().unwrap_or(false),
            verify: field(&v, "verify"),
            ms: v["ms"].as_u64().unwrap_or(0),
            in_tok: v["inTok"].as_u64().unwrap_or(0),
            out_tok: v["outTok"].as_u64().unwrap_or(0),
            // ISO `2026-12-05T07:16:12Z` → `12-05 07:16`: the time alone is ambiguous across days.
            at: ts.get(5..16).unwrap_or("").replace('T', " "),
            log,
            runbook,
        });
    }
}

impl App {
    /// One line into the engine's stdin; the menu loop reads it as its next answer.
    fn send(&mut self, line: &str) -> bool {
        match self.engine.as_mut() {
            Some(e) => {
                e.stdin.write_all(format!("{line}\n").as_bytes()).is_ok() && e.stdin.flush().is_ok()
            }
            None => false,
        }
    }

    /// M3: the engine reads `m <model>` as one line (see runner.mjs `pick`), so the picker never
    /// has to replay the CLI's filter-then-number asks. The next `menu` event confirms the value.
    fn set_model(&mut self, model: String) {
        let cleared = model.is_empty() || model == "default";
        if self.send(&format!("m {}", if cleared { "default" } else { &model })) {
            self.model = if cleared { String::new() } else { model };
        }
    }

    fn set_thinking(&mut self, level: String) {
        let cleared = level.is_empty() || level == "default";
        if self.send(&format!("t {}", if cleared { "default" } else { &level })) {
            self.thinking = if cleared { String::new() } else { level };
        }
    }

    /// Runs the runbook by its file name (the engine's menu accepts an exact name), so reloading
    /// the list never sends the wrong runbook.
    fn start(&mut self, name: String) {
        if self.running {
            return;
        }
        if !self.send(&name) {
            self.error = Some("engine not running (node engine/runner.mjs --ui)".to_owned());
            return;
        }
        self.running = true;
        self.blocks.clear();
        self.verify.clear();
        self.summary = None;
        self.error = None;
        self.raw = false;
        self.raw_text = None;
        self.state_view = false;
        self.sidebar.set_open(false);
        self.sidebar.end_peek();
    }

    /// First Stop tap: arm the confirm and arm a wake so `poll` lapses it if not confirmed.
    fn arm_stop(&mut self, tx: &mut Tx) {
        let due = tx.clock() + 2.5;
        self.stop_due = Some(due);
        tx.wake_at(due);
    }

    /// Second Stop tap: ask the engine to kill the run. `done` then arrives with `stopped: true`.
    fn confirm_stop(&mut self) {
        self.stop_due = None;
        self.stopping = true;
        self.send("cancel");
    }

    /// Flip the "delete sessions" toggle and tell the engine to remember it.
    fn toggle_delete(&mut self) {
        let want = !self.delete;
        if self.send(&format!("d {}", if want { "on" } else { "off" })) {
            self.delete = want;
        }
    }

    fn toggle_raw(&mut self) {
        self.raw = !self.raw;
        if !self.raw {
            return;
        }
        self.raw_text = self.log.as_deref().map(|path| match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) => format!("cannot read {path}: {e}"),
        });
    }

    /// M4: `.state/<runbook>.json` for the selected runbook (base = filename without extension).
    fn state_path(&self) -> Option<String> {
        let name = self.selected.as_deref()?;
        let base = name.rsplit_once('.').map_or(name, |(b, _)| b);
        (!self.root.is_empty()).then(|| join_path(&self.root, &format!(".state/{base}.json")))
    }

    /// Open the state editor with the file's current JSON (or `{}` when there is none).
    fn open_state(&mut self) {
        let json = self
            .state_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_else(|| "{}\n".to_owned());
        self.state_edit.replace_text(json);
        self.state_msg = None;
        self.state_view = true;
        self.settings = false;
        self.raw = false;
        self.sidebar.set_open(false);
        self.sidebar.end_peek();
    }

    /// Write the editor back to `.state/<runbook>.json`. Only a JSON object is written: a typo must
    /// not leave the file the engine reads at the start of a run in a state it cannot parse.
    fn save_state(&mut self) {
        let Some(path) = self.state_path() else {
            self.state_msg = Some("pick a runbook first".to_owned());
            return;
        };
        match serde_json::from_str::<Value>(&self.state_edit.text) {
            Ok(v) if v.is_object() => {
                if let Some(dir) = std::path::Path::new(&path).parent() {
                    if let Err(e) = std::fs::create_dir_all(dir) {
                        self.state_msg = Some(format!("cannot create {}: {e}", dir.display()));
                        return;
                    }
                }
                let body = serde_json::to_string_pretty(&v).unwrap_or_default();
                self.state_msg = Some(match std::fs::write(&path, body + "\n") {
                    Ok(()) => format!("saved {path}"),
                    Err(e) => format!("cannot write {path}: {e}"),
                });
            }
            Ok(_) => self.state_msg = Some("state must be a JSON object".to_owned()),
            Err(e) => self.state_msg = Some(format!("invalid JSON: {e}")),
        }
    }

    /// M4: show a past run's NDJSON in the raw view.
    fn open_log(&mut self, path: String) {
        self.raw_text = std::fs::read_to_string(&path).ok();
        self.log = Some(path);
        self.raw = true;
        self.settings = false;
        self.state_view = false;
        self.sidebar.set_open(false);
        self.sidebar.end_peek();
    }
}

// --- view ------------------------------------------------------------------

fn view(s: &App, cx: &mut Cx<App>) -> El {
    let dark = s.dark.unwrap_or_else(|| cx.system_dark());
    // The native title bar follows the app's appearance, not the OS's (see `apply_native_bar`).
    sync_native_bar(dark);
    let k = theme::kit(dark);
    let mut layers = Vec::new();
    let main = if s.settings {
        settings(s, k, &mut layers)
    } else if s.state_view {
        state(s, k)
    } else if s.raw {
        raw_view(s, k)
    } else {
        stream(s, k)
    };
    let toolbar = if s.settings {
        Toolbar::new()
            .leading(toolbar_title("Settings", k))
            .trailing(toolbar_button("Done", false, |s: &mut App| s.settings = false, k))
    } else if s.state_view {
        Toolbar::new()
            .leading(toolbar_title("State", k))
            .trailing(toolbar_button("Save", false, |s: &mut App| s.save_state(), k))
            .trailing(toolbar_button("Done", false, |s: &mut App| s.state_view = false, k))
    } else {
        // The name goes in the *leading* slot, not `Toolbar::title`: the kit spans `title` across
        // the whole band and paints the trailing buttons over it, so "Running…" widening the Run
        // button pushed "Log" across "stepwright" at 390 pt. Leading truncates before that.
        let t = Toolbar::new().leading(drawer_button(k)).leading(toolbar_title("stepwright", k));
        if s.raw {
            t.trailing(toolbar_button("Stream", false, |s: &mut App| s.raw = false, k))
        } else {
            t.trailing(toolbar_button("Log", s.log.is_none(), |s: &mut App| s.toggle_raw(), k))
                .trailing(run_stop_button(s, k))
        }
    };
    let base = SplitView::new(main)
        .sidebar(&s.sidebar, |s: &mut App| &mut s.sidebar, drawer(s, k))
        .sidebar_peek(SidebarPeek::new())
        // At 390 pt a docked sidebar leaves the main column 70 pt wide with Run off-screen, so
        // the drawer only ever peeks over the stream (PLAN-app.md §3); our own button opens it.
        .hide_sidebar_toggle()
        .toolbar(toolbar)
        // Windows draws its own titlebar, so no traffic lights overlap the content: 0 keeps the
        // headless render (which simulates macOS ones) matching the real window.
        .titlebar_inset(if cfg!(target_os = "macos") { cx.titlebar_inset() } else { 0.0 })
        .build(k);
    rune_kit::root(base, layers)
}

/// A screen's name for the toolbar's *leading* slot. `Toolbar::title` centres it across the whole
/// band, where a trailing button lands on top of it at 390 pt.
fn toolbar_title(t: &str, k: &Kit) -> El {
    text(t.to_owned()).font(k.ty.ui_medium).color(k.c.text_base).truncate()
}

/// The drawer's only way in: `peek` slides the runbook list over the stream without docking it.
fn drawer_button(k: &Kit) -> El {
    IconButton::new(&rune_kit::shell::SIDEBAR)
        .variant(IconButtonVariant::GhostMuted)
        .label("Runbooks")
        .help("Runbooks")
        .on_press(|s: &mut App| s.sidebar.peek())
        .build(k)
}

/// shortcut: ExtraLarge buttons are 36 pt tall, not the 44 pt the plan asks for — desktop-only
/// window; raise it once rune-kit has a larger `ControlSize` or the buttons get their own pad.
fn toolbar_button(label: &str, disabled: bool, f: fn(&mut App), k: &Kit) -> El {
    let b = Button::new(label).control_size(ControlSize::ExtraLarge);
    let b = if disabled { b } else { b.on_press(f) };
    b.build(k)
}

/// Like `toolbar_button`, for a handler that needs the window clock (the Stop timer).
fn toolbar_button_tx(label: &str, disabled: bool, f: fn(&mut App, &mut Tx), k: &Kit) -> El {
    let b = Button::new(label).control_size(ControlSize::ExtraLarge);
    let b = if disabled { b } else { b.on_press_tx(f) };
    b.build(k)
}

/// The one toolbar control that is Run or Stop — it morphs, so the 390 pt bar keeps two buttons.
/// Stop is two taps: the first arms "Confirm" (and lapses after a couple of seconds), the second
/// sends `cancel`; "Stopping…" waits for the engine's `done`.
fn run_stop_button(s: &App, k: &Kit) -> El {
    if !s.running {
        return toolbar_button_tx("Run", s.selected.is_none(), |s, _| {
            if let Some(n) = s.selected.clone() {
                s.start(n);
            }
        }, k);
    }
    if s.stopping {
        return toolbar_button_tx("Stopping…", true, |_, _| {}, k);
    }
    if s.stop_due.is_some() {
        return toolbar_button_tx("Confirm", false, |s, _| s.confirm_stop(), k);
    }
    toolbar_button_tx("Stop", false, |s, tx| s.arm_stop(tx), k)
}

fn drawer(s: &App, k: &Kit) -> El {
    let mut sb = Sidebar::new().label("Runbooks").row_height(52.0);
    if s.runbooks.is_empty() {
        let msg = if s.root.is_empty() {
            "waiting for the engine…".to_owned()
        } else {
            format!("no runbooks in {}", s.root)
        };
        sb = sb.child(text(msg).font(k.ty.ui).color(k.c.text_muted));
    }
    for name in s.runbooks.iter() {
        let chosen = name.clone();
        let row = SidebarRow::new(name.clone())
            .height(52.0)
            .selected(s.selected.as_deref() == Some(name.as_str()))
            .on_select(move |a: &mut App, _: &mut Tx| a.selected = Some(chosen.clone()));
        sb = sb.child(row.build(k).key(format!("book-{name}")));
    }
    // M4: past runs (newest first) under the runbooks; tapping one shows its log.
    if !s.history.is_empty() {
        sb = sb.child(SidebarHeader::new("recent runs").count(s.history.len()).build(k).key("hist-head"));
        for (i, h) in s.history.iter().enumerate() {
            let log = h.log.clone();
            let row = SidebarRow::new(h.runbook.clone())
                .height(44.0)
                .subtitle(format!(
                    "{} {} · {:.1}s · {}/{} tok",
                    if h.ok { "✓" } else { "✗" },
                    h.verify,
                    h.ms as f64 / 1000.0,
                    h.in_tok,
                    h.out_tok
                ))
                .detail(h.at.clone())
                .on_select(move |a: &mut App, _: &mut Tx| a.open_log(log.clone()));
            sb = sb.child(row.build(k).key(format!("hist{i}")));
        }
    }
    // M3: the picker's way in — the drawer keeps the 390 pt toolbar free of extra buttons.
    // Opening settings closes the drawer, or the peeked drawer would sit over the picker.
    // `set_open(false)` is a no-op while peeking, so end the peek too.
    let open_settings = |a: &mut App, _: &mut Tx| {
        a.settings = true;
        a.sidebar.set_open(false);
        a.sidebar.end_peek();
    };
    let model_row = SidebarRow::new(format!("model: {}", level(&s.model)))
        .height(44.0)
        .on_select(open_settings);
    let think_row = SidebarRow::new(format!("thinking: {}", level(&s.thinking)))
        .height(44.0)
        .on_select(open_settings);
    // M4: the state editor's way in, next to the model/thinking rows. Reload and the delete
    // toggle live on the Settings screen (they're set-once, not per-run).
    let state_row = SidebarRow::new(format!("state: {}", s.selected.as_deref().unwrap_or("—")))
        .height(44.0)
        .on_select(|a: &mut App, _: &mut Tx| a.open_state());
    let footer = col()
        .gap(2.0)
        .child(model_row.build(k).key("pick-model"))
        .child(think_row.build(k).key("pick-thinking"))
        .child(state_row.build(k).key("pick-state"));
    sb.footer(footer).build(k)
}

/// M3: full-screen settings (PLAN-app.md §3: popover anchors don't fit at 390 pt, so the choice
/// gets its own screen): model/thinking, appearance, and the two set-once controls — reload
/// runbooks and the delete-sessions toggle. Values go back to the engine as `m`/`t`/`d`/`r` lines.
fn settings(s: &App, k: &Kit, layers: &mut Vec<El>) -> El {
    let options: Vec<ComboboxOption> =
        s.models.iter().map(|m| ComboboxOption::new(m.clone(), m.clone())).collect();
    let picker = Combobox::new("model", &s.combo, &options, |s: &mut App| &mut s.combo)
        .label("Model")
        .placeholder("default (opencode)")
        .current((!s.model.is_empty()).then_some(s.model.as_str()))
        .width(358.0)
        .max_height(360.0)
        .empty_message("no model matches")
        .on_choose(|s: &mut App, id, _| s.set_model(id.to_owned()))
        .build(k, layers);

    let mut labels = vec!["default".to_owned()];
    labels.extend(s.variants.iter().cloned());
    let selected = s.variants.iter().position(|v| *v == s.thinking).map(|i| i + 1).unwrap_or(0);
    let thinking = SegmentedControl::new(&labels, Some(selected))
        .label("Thinking")
        .width(None)
        .on_pick(|s: &mut App, i, _| {
            let level = if i == 0 { "default".to_owned() } else { s.variants.get(i - 1).cloned().unwrap_or_else(|| "default".to_owned()) };
            s.set_thinking(level);
        })
        .build(k);

    let appearance = appearance(s, k);

    // Re-scan `runbooks/` and redraw the list; the engine re-emits `menu`.
    let reload = Button::new("Reload runbooks")
        .control_size(ControlSize::ExtraLarge)
        .expanded(true)
        .on_press(|a: &mut App| { a.send("r"); })
        .build(k);
    // Keep finished runs out of the OpenCode store (the engine deletes them).
    let delete = Switch::new(s.delete)
        .label("delete sessions")
        .on_toggle(|a: &mut App| a.toggle_delete())
        .build(k);

    let body = col()
        .key("settings")
        .w_full()
        .gap(8.0)
        .padding(16.0)
        .child(text("model".to_owned()).font(k.ty.small).color(k.c.text_muted))
        .child(picker)
        .child(text("thinking".to_owned()).font(k.ty.small).color(k.c.text_muted))
        .child(thinking)
        .child(text("appearance".to_owned()).font(k.ty.small).color(k.c.text_muted))
        .child(appearance)
        .child(text("runbooks".to_owned()).font(k.ty.small).color(k.c.text_muted))
        .child(col().key("reload-runbooks").child(reload))
        .child(text("sessions".to_owned()).font(k.ty.small).color(k.c.text_muted))
        .child(col().padding(4.0).key("delete-toggle").child(delete));
    col().key("settings-scroll").w_full().h_full().scroll(ScrollSpec { stick_bottom: false }).child(body)
}

/// Light/dark override. `system` (the default) leaves `App::dark` as `None`, so the window keeps
/// following the OS; the other two force one appearance for every screen. The pick is written to
/// `.state/_appearance.txt` (`load_appearance`), so it survives a restart.
fn appearance(s: &App, k: &Kit) -> El {
    let selected = match s.dark {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    SegmentedControl::new(&["system", "light", "dark"], Some(selected))
        .label("Appearance")
        .width(None)
        .on_pick(|s: &mut App, i, _| {
            s.dark = match i {
                1 => Some(false),
                2 => Some(true),
                _ => None,
            };
            save_appearance(s.dark);
        })
        .build(k)
}

/// M4: view/edit `.state/<runbook>.json` on its own screen, like settings. Save validates first
/// (`App::save_state`), so a typo never overwrites the file the engine reads at run start.
fn state(s: &App, k: &Kit) -> El {
    let path = s.state_path().unwrap_or_else(|| "pick a runbook in the drawer".to_owned());
    let editor = TextArea::new(&s.state_edit)
        .label("State JSON")
        .width(Some(358.0))
        .rows(20)
        .max_height(600.0)
        .on_edit(|s: &mut App| &mut s.state_edit)
        .build(k);
    let mut body = col()
        .key("state")
        .w_full()
        .gap(8.0)
        .padding(16.0)
        .child(text(path).font(k.ty.small).color(k.c.text_muted))
        .child(editor);
    if let Some(m) = &s.state_msg {
        let saved = m.starts_with("saved");
        body = body.child(text(m.clone()).font(k.ty.small).color(if saved { k.c.success.fg } else { k.c.danger.fg }));
    }
    col().key("state-scroll").w_full().h_full().scroll(ScrollSpec { stick_bottom: false }).child(body)
}

fn stream(s: &App, k: &Kit) -> El {
    let mut body = col().key("stream").w_full().gap(8.0).padding(16.0);
    if s.blocks.is_empty() {
        body = body.child(
            text(if s.running { "starting…" } else { "Pick a runbook in the drawer (or the edge), then Run." })
                .font(k.ty.body)
                .color(k.c.text_muted),
        );
    }
    for (i, b) in s.blocks.iter().enumerate() {
        body = body.child(block_el(i, b, k));
    }
    if !s.verify.is_empty() {
        body = body.child(verify_el(s, k));
    }
    if let Some(sum) = &s.summary {
        body = body.child(summary_el(sum, k));
    }
    if let Some(e) = &s.error {
        body = body.child(
            row().key("error").w_full().padding(12.0).radius(k.radius.md).fill(k.c.danger.bg)
                .child(text(e.clone()).font(k.ty.ui).color(k.c.danger.fg)),
        );
    }
    col().key("scroll").w_full().h_full().scroll(ScrollSpec { stick_bottom: true }).child(body)
}

fn block_el(i: usize, b: &Block, k: &Kit) -> El {
    match b {
        Block::Step(n) => row()
            .key(format!("step{i}"))
            .w_full()
            .center_y()
            .gap(8.0)
            .child(Badge::new(format!("step {n}")).build(k)),
        Block::Tool { tool, input } => Card::new().title(tool.clone(), None).description(input.clone()).build(k),
        Block::Text(t) => Card::new().child(Markdown::new(t.clone()).streaming(true).build(k)).build(k),
        Block::Finish { reason, input, output, cost } => text(format!("└ {reason} · {input}/{output} tok · ${cost:.4}"))
            .font(k.ty.small)
            .color(k.c.text_muted),
    }
}

fn verify_el(s: &App, k: &Kit) -> El {
    let pass = s.verify.iter().filter(|v| v.pass).count();
    let mut card = Card::new().title(format!("verify {pass}/{}", s.verify.len()), None);
    for v in &s.verify {
        let state = if v.pass { k.c.success } else { k.c.danger };
        card = card.child(
            row()
                .w_full()
                .gap(8.0)
                .child(text(if v.pass { "✓" } else { "✗" }).font(k.ty.ui_medium).color(state.fg))
                .child(col().child(text(v.item.clone()).font(k.ty.ui).color(k.c.text_base)).child(
                    text(v.note.clone()).font(k.ty.small).color(k.c.text_muted),
                )),
        );
    }
    card.build(k)
}

fn summary_el(sum: &Summary, k: &Kit) -> El {
    let (label, color) = if sum.stopped {
        ("■ stopped", k.c.warning.fg)
    } else if sum.ok {
        ("✓ done", k.c.success.fg)
    } else {
        ("✗ failed", k.c.danger.fg)
    };
    let line = format!(
        "{label} exit · {:.1}s · {}/{} tok · ${:.4}",
        sum.ms as f64 / 1000.0,
        sum.in_tok,
        sum.out_tok,
        sum.cost
    );
    Card::new()
        .title(line, None)
        .description(sum.delta.as_ref().map_or("first run".to_owned(), |(t, tok)| format!("vs previous run: {t} time · {tok} tokens")))
        .accent(color)
        .build(k)
}

fn raw_view(s: &App, k: &Kit) -> El {
    let text_body = s.raw_text.clone().unwrap_or_else(|| "no log yet".to_owned());
    let lines: Vec<&str> = text_body.lines().collect();
    let shown = lines.len().saturating_sub(MAX_LOG_LINES);
    let mut body = col().key("raw").w_full().gap(2.0).padding(12.0);
    if shown > 0 {
        body = body.child(text(format!("…{shown} earlier lines")).font(k.ty.small).color(k.c.text_muted));
    }
    for line in &lines[shown..] {
        body = body.child(text((*line).to_owned()).font(k.ty.mono).color(k.c.text_base));
    }
    col().key("raw-scroll").w_full().h_full().scroll_xy().child(body)
}

// --- main ------------------------------------------------------------------

/// Scene data for the headless renders (`--scene run|settings|state`); a real run overwrites it
/// from the engine's events.
fn seed(s: &mut App) {
    s.runbooks = vec!["_selftest.md".to_owned(), "stepwright.txt".to_owned()];
    s.root = "runbooks".to_owned();
    s.selected = Some("_selftest.md".to_owned());
    s.model = "dotblue/deepseek/deepseek-v4.1-flash".to_owned();
    s.thinking = "medium".to_owned();
    s.models = vec![
        "dotblue/anthropic/claude-haiku-5.5".to_owned(),
        "dotblue/deepseek/deepseek-v4.1-flash".to_owned(),
        "dotblue/openai/gpt-6-luna".to_owned(),
        "dotblue/z-ai/glm-5.3".to_owned(),
    ];
    s.variants = vec!["low".to_owned(), "medium".to_owned(), "high".to_owned()];
    s.log = Some("logs/_selftest-2026-11-29T05-21-30-348Z.jsonl".to_owned());
    s.blocks = vec![
        Block::Step(1),
        Block::Tool { tool: "read".to_owned(), input: "woke.cmd".to_owned() },
        Block::Step(2),
        Block::Tool { tool: "shell".to_owned(), input: "node --version".to_owned() },
        Block::Finish { reason: "stop".to_owned(), input: 10916, output: 351, cost: 0.0 },
        Block::Text("Both checks passed: `woke.cmd` sets the code page and runs `runner.mjs`, and Node is v22.17.0.".to_owned()),
    ];
    s.verify = vec![
        Verify { item: "Read woke.cmd with the read tool".to_owned(), pass: true, note: "4 lines, chcp + node runner.mjs".to_owned() },
        Verify { item: "Run node --version".to_owned(), pass: true, note: "v22.17.0".to_owned() },
    ];
    s.summary = Some(Summary { ok: true, stopped: false, ms: 3441, in_tok: 21643, out_tok: 446, cost: 0.0, delta: Some(("-31%".to_owned(), "+2%".to_owned())) });
    s.history = vec![
        Hist { runbook: "_selftest.md".to_owned(), ok: true, verify: "4/4".to_owned(), ms: 6512, in_tok: 26730, out_tok: 939, at: "12:48".to_owned(), log: "runbooks/logs/_selftest-2026-11-29T05-48-18-303Z.jsonl".to_owned() },
        Hist { runbook: "_selftest.md".to_owned(), ok: false, verify: "3/4".to_owned(), ms: 9330, in_tok: 28410, out_tok: 982, at: "12:49".to_owned(), log: "runbooks/logs/_selftest-2026-11-29T05-49-00-843Z.jsonl".to_owned() },
    ];
    s.state_edit.replace_text("{\n  \"lastCheck\": \"v22.17.0\"\n}\n");
}

fn main() {
    // The title-bar/taskbar icon (the Dock's on macOS) from the bytes baked into the exe; a
    // headless render opens no window, so skip the decode.
    if !rune::is_headless() {
        let _ = rune::set_app_icon(&include_bytes!("../assets/icon.png")[..]);
    }
    rune::App::new(AppSpec {
        scenes: &[
            ("run", |s: &mut App| seed(s)),
            ("running", |s: &mut App| {
                seed(s);
                s.running = true;
            }),
            ("settings", |s: &mut App| {
                seed(s);
                s.settings = true;
            }),
            ("state", |s: &mut App| {
                seed(s);
                s.state_view = true;
            }),
        ],
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("stepwright", SIZE, init, view)
    })
    // Native title bar: Windows draws the caption buttons in their usual place, and DWM repaints
    // it to the app's appearance (`apply_native_bar`) instead of the OS light/dark setting.
    .window_options(WindowOptions { resizable: false, min_size: Some((320.0, 400.0)), ..Default::default() })
    // The HWND DWM needs, kept for `apply_native_bar`; the guard resets so the new window's bar
    // gets the app's appearance again.
    .on_window(|h| {
        let _ = WINDOW.set(h.clone());
        NATIVE_DARK.store(0, Ordering::Relaxed);
    })
    .run();
}
