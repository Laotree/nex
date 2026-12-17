//! Rex plugins: Lua 5.1 code that adds actions and keys, as in Rex
//! (`~/.config/nex/init.lua`, which `require`s what's in
//! `~/.config/nex/plugins/`). The code runs on a thread of its own, since
//! the `rex` API blocks (a picker returns the choice); what only the app
//! can do (pickers, windows, splits) goes to TSX as a host call and waits
//! for its answer.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_channel::mpsc::UnboundedSender;
use mlua::{DeserializeOptions, Function, Lua, LuaOptions, LuaSerdeExt, SerializeOptions, StdLib, Table, Value};
use serde_json::{Value as Json, json};

const PRELUDE: &str = include_str!("rex.lua");

/// Messages to the plugin thread.
enum Msg {
    Run { name: String, ctx: Json, args: Json },
    Reload,
}

struct Runtime {
    tx: mpsc::Sender<Msg>,
}

static RUNTIME: OnceLock<Mutex<Option<Runtime>>> = OnceLock::new();
static EVENTS: OnceLock<Mutex<Option<UnboundedSender<Json>>>> = OnceLock::new();
static PENDING: OnceLock<Mutex<HashMap<u64, mpsc::Sender<Json>>>> = OnceLock::new();
static NEXT_CALL: AtomicU64 = AtomicU64::new(1);

fn pending() -> &'static Mutex<HashMap<u64, mpsc::Sender<Json>>> {
    PENDING.get_or_init(Default::default)
}

fn emit(event: Json) {
    if let Some(tx) = EVENTS.get_or_init(Default::default).lock().unwrap().as_ref() {
        let _ = tx.unbounded_send(event);
    }
}

/// Where Nex's config lives: `$XDG_CONFIG_HOME/nex`, `~/.config/nex`
/// (macOS too, as Rex's `~/.config/rex`), `%APPDATA%\nex` on Windows.
/// Not `NEX_HOME`: that is where the server keeps its data.
pub fn config_dir() -> PathBuf {
    if cfg!(windows) {
        if let Ok(d) = std::env::var("APPDATA") {
            return PathBuf::from(d).join("nex");
        }
    }
    if let Ok(d) = std::env::var("XDG_CONFIG_HOME") {
        if !d.is_empty() {
            return PathBuf::from(d).join("nex");
        }
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    home.join(".config").join("nex")
}

/// Starts the plugin thread (once) and sends its events to `events`:
/// `{ type: "state", ... }` after each load, `{ type: "host", id, kind,
/// params }` for host calls, `{ type: "error", ... }` and `{ type: "log", ...
/// }`.
pub fn start(events: UnboundedSender<Json>) {
    *EVENTS.get_or_init(Default::default).lock().unwrap() = Some(events);
    let mut rt = RUNTIME.get_or_init(Default::default).lock().unwrap();
    if let Some(rt) = rt.as_ref() {
        let _ = rt.tx.send(Msg::Reload);
        return;
    }
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("nex-plugins".into())
        .spawn(move || thread_main(rx))
        .expect("plugin thread");
    *rt = Some(Runtime { tx });
}

fn send(msg: Msg) {
    if let Some(rt) = RUNTIME.get_or_init(Default::default).lock().unwrap().as_ref() {
        let _ = rt.tx.send(msg);
    }
}

/// Loads the plugins again. A call still waiting on the app (an open
/// picker) is answered "cancelled" first, so the reload doesn't wait on it.
pub fn reload() {
    for (_, tx) in pending().lock().unwrap().drain() {
        let _ = tx.send(json!({ "error": "cancelled" }));
    }
    send(Msg::Reload);
}

pub fn run(name: String, ctx: Json, args: Json) {
    send(Msg::Run { name, ctx, args });
}

/// The app's answer to host call `id`: `{ value }` or `{ error }`.
pub fn reply(id: u64, answer: Json) {
    if let Some(tx) = pending().lock().unwrap().remove(&id) {
        let _ = tx.send(answer);
    }
}

/// A Lua with the standard libraries, debug included: plugins tell which
/// plugin registered an action from it, and Rex gives them all of Lua.
fn new_lua() -> Lua {
    // SAFETY: the debug library lets plugin code inspect the stack; it is
    // the person's own code, as trusted as their shell config.
    unsafe { Lua::unsafe_new_with(StdLib::ALL_SAFE | StdLib::DEBUG, LuaOptions::new()) }
}

fn thread_main(rx: mpsc::Receiver<Msg>) {
    loop {
        let lua = new_lua();
        let state = load(&lua);
        emit(state);
        loop {
            match rx.recv() {
                Ok(Msg::Run { name, ctx, args }) => {
                    if let Err(e) = run_action(&lua, &name, &ctx, &args) {
                        emit(json!({ "type": "error", "action": name, "message": message(&e) }));
                    }
                }
                Ok(Msg::Reload) => break,
                Err(_) => return,
            }
        }
    }
}

fn message(e: &mlua::Error) -> String {
    match e {
        mlua::Error::CallbackError { cause, .. } => message(cause),
        // What the person reads: the message, not Lua's stack traceback.
        mlua::Error::RuntimeError(m) => m.split("\nstack traceback:").next().unwrap_or(m).to_owned(),
        e => e.to_string(),
    }
}

fn ser() -> SerializeOptions {
    SerializeOptions::new().serialize_none_to_null(false).serialize_unit_to_null(false)
}

fn de() -> DeserializeOptions {
    DeserializeOptions::new().deny_unsupported_types(false).deny_recursive_tables(false)
}

fn to_lua(lua: &Lua, v: &Json) -> mlua::Result<Value> {
    lua.to_value_with(v, ser())
}

fn from_lua(lua: &Lua, v: Value) -> mlua::Result<Json> {
    lua.from_value_with(v, de())
}

fn run_action(lua: &Lua, name: &str, ctx: &Json, args: &Json) -> mlua::Result<()> {
    let run: Function = lua.globals().get("__nex_run")?;
    run.call::<Value>((name, to_lua(lua, ctx)?, to_lua(lua, args)?))?;
    Ok(())
}

/// Sets up `rex`, runs init.lua and reports what it registered.
fn load(lua: &Lua) -> Json {
    let dir = config_dir();
    let init = dir.join("init.lua");
    let mut errors: Vec<String> = Vec::new();
    if let Err(e) = install(lua, &dir) {
        errors.push(message(&e));
    } else if init.is_file() {
        let loaded = std::fs::read_to_string(&init)
            .map_err(mlua::Error::external)
            .and_then(|code| lua.load(code).set_name(format!("@{}", init.display())).exec());
        if let Err(e) = loaded {
            errors.push(message(&e));
        }
    }
    let state = lua
        .globals()
        .get::<Function>("__nex_state")
        .and_then(|f| f.call::<Value>(()))
        .and_then(|v| from_lua(lua, v))
        .unwrap_or_else(|_| json!({}));
    json!({
        "type": "state",
        "configDir": dir.to_string_lossy(),
        "init": init.is_file(),
        "installed": installed_plugins(&dir),
        "actions": state.get("actions").cloned().filter(Json::is_array).unwrap_or_else(|| json!([])),
        "binds": state.get("binds").cloned().filter(Json::is_array).unwrap_or_else(|| json!([])),
        "errors": errors,
    })
}

/// What's in plugins/: directories and .lua files, by name.
fn installed_plugins(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("plugins"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let path = e.path();
            if path.is_dir() {
                Some(name)
            } else {
                name.strip_suffix(".lua").map(str::to_owned)
            }
        })
        .collect();
    names.sort();
    names
}

fn install(lua: &Lua, dir: &std::path::Path) -> mlua::Result<()> {
    // `require("plugins.diffdeck")` finds plugins/diffdeck/init.lua.
    let package: Table = lua.globals().get("package")?;
    let d = dir.to_string_lossy().replace('\\', "/");
    let path: String = package.get("path")?;
    package.set("path", format!("{d}/?.lua;{d}/?/init.lua;{path}"))?;

    let n = lua.create_table()?;
    n.set(
        "log",
        lua.create_function(|_, (level, text): (String, String)| {
            match level.as_str() {
                "error" => log::error!("plugin: {text}"),
                "warn" => log::warn!("plugin: {text}"),
                _ => log::info!("plugin: {text}"),
            }
            emit(json!({ "type": "log", "level": level, "message": text }));
            Ok(())
        })?,
    )?;
    n.set(
        "json_encode",
        lua.create_function(|lua, v: Value| {
            let j = from_lua(lua, v)?;
            serde_json::to_string(&j).map_err(mlua::Error::external)
        })?,
    )?;
    n.set(
        "json_decode",
        lua.create_function(|lua, s: String| {
            let j: Json = serde_json::from_str(&s).map_err(mlua::Error::external)?;
            to_lua(lua, &j)
        })?,
    )?;
    n.set(
        "host",
        lua.create_function(|lua, (kind, params): (String, Value)| {
            let params = from_lua(lua, params)?;
            let answer = host_call(&kind, params);
            to_lua(lua, &answer)
        })?,
    )?;
    n.set(
        "exec",
        lua.create_function(|lua, (argv, opts): (Value, Value)| {
            let argv = from_lua(lua, argv)?;
            let opts = from_lua(lua, opts)?;
            let r = exec(&argv, &opts).map_err(mlua::Error::RuntimeError)?;
            to_lua(lua, &r)
        })?,
    )?;
    lua.globals().set("__nex", n)?;
    lua.load(PRELUDE).set_name("@nex/rex.lua").exec()
}

/// Asks the app and waits for its answer (a person may take a while to
/// pick, so up to ten minutes).
fn host_call(kind: &str, params: Json) -> Json {
    let id = NEXT_CALL.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    pending().lock().unwrap().insert(id, tx);
    emit(json!({ "type": "host", "id": id, "kind": kind, "params": params }));
    match rx.recv_timeout(Duration::from_secs(600)) {
        Ok(answer) => answer,
        Err(_) => {
            pending().lock().unwrap().remove(&id);
            json!({ "error": "timeout" })
        }
    }
}

/// Runs `argv` (a list, or a string run by the shell) and waits:
/// `{ ok, code, stdout, stderr }`. Options: `cwd`, `env` (a `false` value
/// unsets), `stdin`, `timeout` (seconds).
pub fn exec(argv: &Json, opts: &Json) -> Result<Json, String> {
    let args: Vec<String> = match argv {
        Json::Array(a) => a.iter().map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())).collect(),
        Json::String(s) if cfg!(windows) => vec!["cmd".into(), "/C".into(), s.clone()],
        Json::String(s) => vec!["/bin/sh".into(), "-c".into(), s.clone()],
        _ => return Err("rex.exec needs a list such as { \"git\", \"status\" }".into()),
    };
    let Some((program, rest)) = args.split_first() else {
        return Err("rex.exec needs a program to run".into());
    };
    let mut cmd = Command::new(program);
    cmd.args(rest).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(cwd) = opts.get("cwd").and_then(Json::as_str) {
        cmd.current_dir(cwd);
    }
    if let Some(env) = opts.get("env").and_then(Json::as_object) {
        for (k, v) in env {
            match v {
                Json::Bool(false) | Json::Null => {
                    cmd.env_remove(k);
                }
                Json::String(s) => {
                    cmd.env(k, s);
                }
                v => {
                    cmd.env(k, v.to_string());
                }
            }
        }
    }
    let mut child = cmd.spawn().map_err(|e| format!("could not run {program}: {e}"))?;
    let input = opts.get("stdin").and_then(Json::as_str).unwrap_or("").to_owned();
    let mut stdin = child.stdin.take();
    let feeder = std::thread::spawn(move || {
        if let Some(s) = stdin.as_mut() {
            let _ = s.write_all(input.as_bytes());
        }
    });
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = out.read_to_end(&mut s);
        s
    });
    let ereader = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = err.read_to_end(&mut s);
        s
    });
    let timeout = opts.get("timeout").and_then(Json::as_f64).map(Duration::from_secs_f64);
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {
                if timeout.is_some_and(|t| started.elapsed() >= t) {
                    let _ = child.kill();
                    timed_out = true;
                    break child.wait().ok();
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let _ = feeder.join();
    let stdout = String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&ereader.join().unwrap_or_default()).into_owned();
    let code = status.and_then(|s| s.code());
    Ok(json!({
        "ok": !timed_out && code == Some(0),
        "code": code,
        "stdout": stdout,
        "stderr": if timed_out { format!("{stderr}timed out") } else { stderr },
        "timed_out": timed_out,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua_with_rex() -> Lua {
        let lua = new_lua();
        install(&lua, std::path::Path::new("/nonexistent")).unwrap();
        lua
    }

    #[test]
    fn registers_actions_and_binds_with_their_plugin() {
        let lua = lua_with_rex();
        lua.load(r#"rex.action{ name = "a", title = "Do A", run = function() end }
                    rex.bind("alt+cmd+g", "a")
                    rex.bind("ctrl+b", function() end)"#)
            .set_name("@/home/x/.config/nex/plugins/diffdeck/init.lua")
            .exec()
            .unwrap();
        let f: Function = lua.globals().get("__nex_state").unwrap();
        let s = from_lua(&lua, f.call::<Value>(()).unwrap()).unwrap();
        assert_eq!(s["actions"][0]["name"], "a");
        assert_eq!(s["actions"][0]["plugin"], "diffdeck");
        assert_eq!(s["actions"][1]["hidden"], true);
        assert_eq!(s["binds"][0]["key"], "alt+cmd+g");
        assert_eq!(s["binds"][1]["action"], "__bind1");
    }

    #[test]
    fn config_dir_is_in_the_home_folder() {
        if cfg!(windows) || std::env::var_os("XDG_CONFIG_HOME").is_some() {
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert_eq!(config_dir(), home.join(".config/nex"));
    }

    #[test]
    fn json_round_trips_and_nil_is_absent() {
        let lua = lua_with_rex();
        let ok: bool = lua
            .load(r#"local t = rex.json.decode('{"a":1,"b":null,"c":[1,2]}')
                     return t.a == 1 and t.b == nil and #t.c == 2 and rex.json.encode({x=true}) == '{"x":true}'"#)
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[cfg(unix)]
    #[test]
    fn exec_reports_output_stdin_and_timeout() {
        let lua = lua_with_rex();
        let ok: bool = lua
            .load(r#"local r = rex.exec({ "cat" }, { stdin = "hi" })
                     local t = rex.exec({ "sleep", "5" }, { timeout = 0.2 })
                     local _, err = rex.exec({ "/no/such/program" })
                     return r.ok and r.stdout == "hi" and not t.ok and err ~= nil"#)
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn unsupported_calls_answer_nil_and_a_reason() {
        let lua = lua_with_rex();
        let ok: bool = lua
            .load(r#"local r, err = rex.call("session.view", {}) return r == nil and err:find("does not support") ~= nil"#)
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn layout_block_keeps_its_options() {
        let lua = lua_with_rex();
        let ok: bool = lua
            .load(r#"local b = rex.layout.block{ flavor = "x", options = { command = { "diffdeck" } } }
                     return b.type == "block" and b.options.command[1] == "diffdeck""#)
            .eval()
            .unwrap();
        assert!(ok);
    }
}

#[cfg(test)]
mod catalog_tests {
    //! The catalog's DiffDeck and Linear plugins, loaded as Rex loads them,
    //! with the app's side answered here.
    use super::*;

    const DIFFDECK: &str = include_str!("testdata/diffdeck.lua");
    const LINEAR: &str = include_str!("testdata/linear.lua");

    fn load_plugin(lua: &Lua, name: &str, code: &str) {
        let package: Table = lua.globals().get("package").unwrap();
        let preload: Table = package.get("preload").unwrap();
        let f = lua.load(code).set_name(format!("@/cfg/plugins/{name}/init.lua")).into_function().unwrap();
        preload.set(format!("plugins.{name}"), f).unwrap();
    }

    /// Answers host calls on another thread, recording their kinds.
    fn answer_host(answers: Vec<(&'static str, Json)>) -> (std::thread::JoinHandle<Vec<Json>>, ()) {
        let (tx, mut rx) = futures_channel::mpsc::unbounded::<Json>();
        *EVENTS.get_or_init(Default::default).lock().unwrap() = Some(tx);
        let h = std::thread::spawn(move || {
            let mut seen = Vec::new();
            let mut answers = answers.into_iter();
            while let Some((kind, value)) = answers.next() {
                let e = loop {
                    match rx.try_recv() {
                        Ok(e) if e["type"] == "host" => break e,
                        Ok(_) => continue,
                        _ => std::thread::sleep(Duration::from_millis(2)),
                    }
                };
                assert_eq!(e["kind"], kind, "{e}");
                seen.push(e.clone());
                reply(e["id"].as_u64().unwrap(), value);
            }
            seen
        });
        (h, ())
    }

    #[test]
    fn diffdeck_and_linear_register_and_diffdeck_asks_to_install() {
        let lua = new_lua();
        install(&lua, std::path::Path::new("/cfg")).unwrap();
        load_plugin(&lua, "diffdeck", DIFFDECK);
        load_plugin(&lua, "linear", LINEAR);
        lua.load(r#"require("plugins.diffdeck").setup{ key = "alt+cmd+g" }
                    require("plugins.linear").setup()"#)
            .set_name("@/cfg/init.lua")
            .exec()
            .unwrap();
        let state = from_lua(&lua, lua.globals().get::<Function>("__nex_state").unwrap().call::<Value>(()).unwrap()).unwrap();
        let names: Vec<_> = state["actions"].as_array().unwrap().iter().map(|a| (a["name"].as_str().unwrap().to_owned(), a["plugin"].as_str().unwrap().to_owned())).collect();
        assert!(names.contains(&("diffdeck_toggle".into(), "diffdeck".into())), "{names:?}");
        assert!(names.contains(&("linear_start".into(), "linear".into())), "{names:?}");
        assert_eq!(state["binds"][0]["key"], "alt+cmd+g");

        // Toggle with no DiffDeck pane open: lists panes, asks the pane's
        // directory, then (diffdeck not installed here) asks how to install
        // — cancelled — so nothing opens.
        let (h, _) = answer_host(vec![
            ("list_blocks", json!({ "value": { "blocks": [{ "block_id": 7, "window_id": 3, "label": null }] } })),
            ("pick", json!({ "error": "cancelled" })),
        ]);
        run_action(&lua, "diffdeck_toggle", &json!({ "session_id": 1, "block_id": 7 }), &json!({})).unwrap();
        let seen = h.join().unwrap();
        assert_eq!(seen[1]["params"]["title"], "DiffDeck is not installed");
    }
}
