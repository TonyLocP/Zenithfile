//! Lua plugins for Infiniteifle.
//!
//! Plugins live in `<superfile-config>/plugins/` or in Yazi's
//! `<yazi-config>/plugins/`. A plugin is `<name>.yazi/main.lua`,
//! `<name>.yazi/init.lua`, `<name>/init.lua`, `<name>/main.lua` or
//! `<name>.lua`.
//!
//! Run one with `:plugin <name> [args]`. The script returns a table with an
//! `entry` (Yazi style, `function(_, job)`) or `main` function. A small `ya`
//! compatibility layer and a `spf` helper table are available:
//!
//! - `ya.emit(cmd, args)`, `ya.manager_emit`, `ya.notify{...}`, `ya.dbg(...)`
//! - `spf.notify(msg)`, `spf.cd(path)`, `spf.open(path)`, `spf.exec(cmd)`
//! - `cx.active.current.cwd`, `cx.active.current.hovered`, `cx.active.selected`

use mlua::{Lua, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub enum PluginCommand {
    Notify { text: String, error: bool },
    Cd(PathBuf),
    Open(PathBuf),
    Reveal(PathBuf),
    Quit,
    Refresh,
    TabNew,
    TabSwitch(i32),
    Shell(String),
    Select(Vec<PathBuf>),
    ClearSelection,
}

pub struct PluginContext {
    pub cwd: PathBuf,
    pub hovered: Option<(PathBuf, bool)>,
    pub selected: Vec<PathBuf>,
}

fn yazi_config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("YAZI_CONFIG_HOME") {
        let path = PathBuf::from(dir);
        if path.is_absolute() {
            return Some(path);
        }
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("yazi"))
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".config/yazi"))
        })
}

fn plugin_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![crate::config::config_dir().join("plugins")];
    if let Some(yazi) = yazi_config_dir() {
        dirs.push(yazi.join("plugins"));
    }
    dirs
}

fn candidate_files(name: &str, root: &Path) -> Vec<PathBuf> {
    let safe = !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..");
    if !safe {
        return Vec::new();
    }
    let stripped = name.strip_suffix(".yazi").unwrap_or(name);
    vec![
        root.join(stripped).join("init.lua"),
        root.join(stripped).join("main.lua"),
        root.join(format!("{stripped}.yazi")).join("main.lua"),
        root.join(format!("{stripped}.yazi")).join("init.lua"),
        root.join(format!("{stripped}.lua")),
    ]
}

/// Find a plugin script by name. A plugin from Infiniteifle's own folder wins over
/// one with the same name from Yazi's folder.
pub fn find_plugin(name: &str) -> Option<PathBuf> {
    for root in plugin_dirs() {
        for path in candidate_files(name, &root) {
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

/// Names of the plugins that can be run with `:plugin <name>`.
pub fn list_plugins() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for root in plugin_dirs() {
        let Ok(read) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let candidate = if path.is_dir() {
                if let Some(stem) = name.strip_suffix(".yazi") {
                    stem.to_string()
                } else if path.join("init.lua").is_file() || path.join("main.lua").is_file() {
                    name.clone()
                } else {
                    continue;
                }
            } else if let Some(stem) = name.strip_suffix(".lua") {
                stem.to_string()
            } else {
                continue;
            };
            if !out.contains(&candidate) {
                out.push(candidate);
            }
        }
    }
    out.sort();
    out
}

fn base_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string())
}

fn resolve_path(cwd: &Path, raw: &str) -> PathBuf {
    let expanded = crate::fs::expand_tilde(raw);
    if expanded.is_absolute() {
        expanded
    } else {
        cwd.join(expanded)
    }
}

fn arg_string(args: &Value) -> Option<String> {
    match args {
        Value::String(s) => s.to_str().ok().map(|s| s.to_string()),
        Value::Table(t) => match t.get::<Value>(1) {
            Ok(Value::String(s)) => s.to_str().ok().map(|s| s.to_string()),
            _ => t
                .get::<Option<String>>("url")
                .ok()
                .flatten()
                .or_else(|| t.get::<Option<String>>("target").ok().flatten())
                .or_else(|| t.get::<Option<String>>("path").ok().flatten()),
        },
        _ => None,
    }
}

fn arg_is_hovered(args: &Value) -> bool {
    if let Value::Table(t) = args {
        let hovered = t.get::<Option<bool>>("hovered").ok().flatten().unwrap_or(false);
        if hovered {
            return true;
        }
    }
    matches!(args, Value::Nil)
}

fn arg_paths(args: &Value, ctx: &PluginContext) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Value::Table(t) = args {
        if let Ok(urls) = t.get::<Value>("urls") {
            match urls {
                Value::String(s) => {
                    if let Ok(s) = s.to_str() {
                        out.push(resolve_path(&ctx.cwd, &s));
                    }
                }
                Value::Table(u) => {
                    for v in u.sequence_values::<Value>().flatten() {
                        if let Some(s) = arg_string(&v) {
                            out.push(resolve_path(&ctx.cwd, &s));
                        }
                    }
                }
                _ => {}
            }
        }
        if let Ok(Value::String(s)) = t.get::<Value>(1) {
            if let Ok(s) = s.to_str() {
                out.push(resolve_path(&ctx.cwd, &s));
            }
        }
    }
    if out.is_empty() {
        if let Some((path, _)) = &ctx.hovered {
            out.push(path.clone());
        }
    }
    out
}

pub fn run(name: &str, args: &str, ctx: &PluginContext) -> Result<Vec<PluginCommand>, String> {
    let Some(script) = find_plugin(name) else {
        return Err(format!("plugin '{name}' not found (try :plugins)"));
    };
    let code = std::fs::read_to_string(&script)
        .map_err(|err| format!("cannot read {}: {err}", script.display()))?;
    let lua = Lua::new();
    let commands: Arc<Mutex<Vec<PluginCommand>>> = Arc::new(Mutex::new(Vec::new()));

    let globals = lua.globals();

    // The `cx` snapshot mirrors the small part of Yazi's state that plugins
    // commonly read.
    let cx = lua.create_table().map_err(|e| e.to_string())?;
    let active = lua.create_table().map_err(|e| e.to_string())?;
    let current = lua.create_table().map_err(|e| e.to_string())?;
    current
        .set("cwd", ctx.cwd.display().to_string())
        .map_err(|e| e.to_string())?;
    let hovered = lua.create_table().map_err(|e| e.to_string())?;
    if let Some((path, is_dir)) = &ctx.hovered {
        let cha = lua.create_table().map_err(|e| e.to_string())?;
        cha.set("is_dir", *is_dir).map_err(|e| e.to_string())?;
        cha.set("is_regular", !*is_dir).map_err(|e| e.to_string())?;
        hovered.set("name", base_name(path)).map_err(|e| e.to_string())?;
        hovered
            .set("url", path.display().to_string())
            .map_err(|e| e.to_string())?;
        hovered.set("cha", cha).map_err(|e| e.to_string())?;
    }
    current.set("hovered", hovered).map_err(|e| e.to_string())?;
    active.set("current", current).map_err(|e| e.to_string())?;
    let selected = lua.create_table().map_err(|e| e.to_string())?;
    for (i, path) in ctx.selected.iter().enumerate() {
        let item = lua.create_table().map_err(|e| e.to_string())?;
        item.set("url", path.display().to_string())
            .map_err(|e| e.to_string())?;
        selected
            .set(i + 1, item)
            .map_err(|e| e.to_string())?;
    }
    active.set("selected", selected).map_err(|e| e.to_string())?;
    let yanked = lua.create_table().map_err(|e| e.to_string())?;
    active.set("yanked", yanked).map_err(|e| e.to_string())?;
    cx.set("active", active).map_err(|e| e.to_string())?;
    globals.set("cx", cx).map_err(|e| e.to_string())?;

    let ya = lua.create_table().map_err(|e| e.to_string())?;
    let emit_commands = commands.clone();
    let emit_cwd = ctx.cwd.clone();
    let emit_hovered = ctx.hovered.clone();
    let emit_ctx = PluginContext {
        cwd: ctx.cwd.clone(),
        hovered: ctx.hovered.clone(),
        selected: ctx.selected.clone(),
    };
    let emit = lua
        .create_function(move |_lua, (cmd, args): (String, Option<Value>)| {
            let args = args.unwrap_or(Value::Nil);
            let mut out = emit_commands.lock().unwrap();
            let resolve = |raw: &str| resolve_path(&emit_cwd, raw);
            match cmd.as_str() {
                "cd" => {
                    if let Some(raw) = arg_string(&args) {
                        out.push(PluginCommand::Cd(resolve(&raw)));
                    } else if let Some((path, _)) = &emit_hovered {
                        out.push(PluginCommand::Cd(path.clone()));
                    }
                }
                "enter" => {
                    let paths = arg_paths(&args, &emit_ctx);
                    if let Some(path) = paths.first() {
                        if path.is_dir() {
                            out.push(PluginCommand::Cd(path.clone()));
                        } else {
                            out.push(PluginCommand::Reveal(path.clone()));
                        }
                    } else if arg_is_hovered(&args) {
                        if let Some((path, is_dir)) = &emit_hovered {
                            if *is_dir {
                                out.push(PluginCommand::Cd(path.clone()));
                            } else {
                                out.push(PluginCommand::Open(path.clone()));
                            }
                        }
                    }
                }
                "open" => {
                    let paths = arg_paths(&args, &emit_ctx);
                    if paths.is_empty() {
                        if let Some((path, is_dir)) = &emit_hovered {
                            if *is_dir {
                                out.push(PluginCommand::Cd(path.clone()));
                            } else {
                                out.push(PluginCommand::Open(path.clone()));
                            }
                        }
                    } else {
                        for path in paths {
                            out.push(PluginCommand::Open(path));
                        }
                    }
                }
                "reveal" => {
                    if let Some(path) = arg_paths(&args, &emit_ctx).into_iter().next() {
                        out.push(PluginCommand::Reveal(path));
                    }
                }
                "quit" => out.push(PluginCommand::Quit),
                "refresh" => out.push(PluginCommand::Refresh),
                "tab_create" | "tab_new" => out.push(PluginCommand::TabNew),
                "tab_switch" => {
                    let idx = match &args {
                        Value::Integer(n) => Some(*n as i32),
                        Value::Table(t) => t
                            .get::<Option<i64>>("i")
                            .ok()
                            .flatten()
                            .or_else(|| t.get::<Option<i64>>(1).ok().flatten())
                            .map(|n| n as i32),
                        _ => None,
                    };
                    if let Some(i) = idx {
                        out.push(PluginCommand::TabSwitch(i));
                    }
                }
                "shell" => {
                    if let Some(cmd) = arg_string(&args) {
                        out.push(PluginCommand::Shell(cmd));
                    }
                }
                "escape" => out.push(PluginCommand::ClearSelection),
                "select" | "toggle" => {
                    let paths = arg_paths(&args, &emit_ctx);
                    if !paths.is_empty() {
                        out.push(PluginCommand::Select(paths));
                    }
                }
                other => out.push(PluginCommand::Notify {
                    text: format!("plugin command '{other}' is not supported"),
                    error: false,
                }),
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    ya.set("emit", emit.clone()).map_err(|e| e.to_string())?;
    ya.set("manager_emit", emit).map_err(|e| e.to_string())?;

    let notify_commands = commands.clone();
    let notify = lua
        .create_function(move |_lua, value: Value| {
            let (title, content, level) = match &value {
                Value::String(s) => (String::new(), s.to_str().map(|s| s.to_string()).unwrap_or_default(), String::new()),
                Value::Table(t) => (
                    t.get::<Option<String>>("title").ok().flatten().unwrap_or_default(),
                    t.get::<Option<String>>("content")
                        .ok()
                        .flatten()
                        .or_else(|| t.get::<Option<String>>(1).ok().flatten())
                        .unwrap_or_default(),
                    t.get::<Option<String>>("level").ok().flatten().unwrap_or_default(),
                ),
                _ => (String::new(), value.to_string().unwrap_or_default(), String::new()),
            };
            let text = if title.is_empty() {
                content
            } else if content.is_empty() {
                title
            } else {
                format!("{title}: {content}")
            };
            let error = level.eq_ignore_ascii_case("error") || level.eq_ignore_ascii_case("warn");
            notify_commands
                .lock()
                .unwrap()
                .push(PluginCommand::Notify { text, error });
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    ya.set("notify", notify).map_err(|e| e.to_string())?;

    let dbg = lua
        .create_function(|lua, args: mlua::Variadic<Value>| {
            let mut parts = Vec::new();
            for value in args {
                parts.push(match value {
                    Value::String(s) => s.to_str().map(|s| s.to_string()).unwrap_or_default(),
                    other => other.to_string().unwrap_or_default(),
                });
            }
            let _ = lua.globals().set("_spf_log", parts.join(" "));
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    ya.set("dbg", dbg.clone()).map_err(|e| e.to_string())?;
    ya.set("err", dbg).map_err(|e| e.to_string())?;

    let sync = lua
        .create_function(|_lua, f: Value| {
            let _ = &f;
            Ok(f)
        })
        .map_err(|e| e.to_string())?;
    ya.set("sync", sync).map_err(|e| e.to_string())?;
    globals.set("ya", ya).map_err(|e| e.to_string())?;

    // spf helper table.
    let spf = lua.create_table().map_err(|e| e.to_string())?;
    let spf_commands = commands.clone();
    let spf_cwd = ctx.cwd.clone();
    let spf_notify = lua
        .create_function(move |_lua, msg: String| {
            spf_commands
                .lock()
                .unwrap()
                .push(PluginCommand::Notify { text: msg, error: false });
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    spf.set("notify", spf_notify).map_err(|e| e.to_string())?;
    let spf_commands = commands.clone();
    let spf_cd = lua
        .create_function(move |_lua, path: String| {
            spf_commands
                .lock()
                .unwrap()
                .push(PluginCommand::Cd(resolve_path(&spf_cwd, &path)));
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    spf.set("cd", spf_cd).map_err(|e| e.to_string())?;
    let spf_commands = commands.clone();
    let spf_cwd = ctx.cwd.clone();
    let spf_open = lua
        .create_function(move |_lua, path: String| {
            spf_commands
                .lock()
                .unwrap()
                .push(PluginCommand::Open(resolve_path(&spf_cwd, &path)));
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    spf.set("open", spf_open).map_err(|e| e.to_string())?;
    let spf_commands = commands.clone();
    let spf_exec = lua
        .create_function(move |_lua, cmd: String| {
            spf_commands.lock().unwrap().push(PluginCommand::Shell(cmd));
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    spf.set("exec", spf_exec).map_err(|e| e.to_string())?;
    globals.set("spf", spf).map_err(|e| e.to_string())?;

    // Minimal `fs` helper used by simple Yazi plugins.
    let fs = lua.create_table().map_err(|e| e.to_string())?;
    let cha = lua
        .create_function(|lua, url: String| {
            let path = crate::fs::expand_tilde(&url);
            let is_dir = path.is_dir();
            let table = lua.create_table()?;
            table.set("is_dir", is_dir)?;
            table.set("is_regular", path.is_file())?;
            Ok(table)
        })
        .map_err(|e| e.to_string())?;
    fs.set("cha", cha).map_err(|e| e.to_string())?;
    let file = lua
        .create_function(|lua, url: String| {
            let path = crate::fs::expand_tilde(&url);
            let table = lua.create_table()?;
            table.set("url", url.clone())?;
            table.set("name", base_name(&path))?;
            let cha = lua.create_table()?;
            cha.set("is_dir", path.is_dir())?;
            cha.set("is_regular", path.is_file())?;
            table.set("cha", cha)?;
            Ok(table)
        })
        .map_err(|e| e.to_string())?;
    fs.set("file", file).map_err(|e| e.to_string())?;
    globals.set("fs", fs).map_err(|e| e.to_string())?;

    // `ui.hide()` is used by interactive Yazi plugins; provide a no-op permit.
    let ui = lua.create_table().map_err(|e| e.to_string())?;
    let hide = lua
        .create_function(|lua, ()| {
            let permit = lua.create_table()?;
            let drop_fn = lua.create_function(|_, ()| Ok(()))?;
            permit.set("drop", drop_fn)?;
            Ok(permit)
        })
        .map_err(|e| e.to_string())?;
    ui.set("hide", hide).map_err(|e| e.to_string())?;
    globals.set("ui", ui).map_err(|e| e.to_string())?;

    let value: Value = lua
        .load(&code)
        .set_name(format!("@{name}"))
        .eval()
        .map_err(|err| err.to_string())?;

    // Build the Yazi-style job table: positional arguments and --key=value.
    let job = lua.create_table().map_err(|e| e.to_string())?;
    let job_args = lua.create_table().map_err(|e| e.to_string())?;
    let mut position = 1usize;
    for token in args.split_whitespace() {
        if let Some(flag) = token.strip_prefix("--") {
            if let Some((key, val)) = flag.split_once('=') {
                let parsed = match val.parse::<i64>() {
                    Ok(n) => Value::Integer(n),
                    Err(_) => match lua.create_string(val) {
                        Ok(s) => Value::String(s),
                        Err(_) => Value::Nil,
                    },
                };
                job_args.set(key, parsed).map_err(|e| e.to_string())?;
            } else {
                job_args.set(flag, true).map_err(|e| e.to_string())?;
            }
        } else {
            let parsed = match token.parse::<i64>() {
                Ok(n) => Value::Integer(n),
                Err(_) => match lua.create_string(token) {
                    Ok(s) => Value::String(s),
                    Err(_) => Value::Nil,
                },
            };
            job_args
                .set(position, parsed)
                .map_err(|e| e.to_string())?;
            position += 1;
        }
    }
    job.set("args", job_args).map_err(|e| e.to_string())?;

    if let Value::Table(table) = value {
        let entry = table
            .get::<Value>("entry")
            .ok()
            .or_else(|| table.get::<Value>("main").ok());
        if let Some(Value::Function(func)) = entry {
            func.call::<Value>((table.clone(), job))
                .map_err(|err| err.to_string())?;
        } else {
            return Err(format!(
                "plugin '{name}' has no entry or main function"
            ));
        }
    }

    let result = commands.lock().unwrap().clone();
    Ok(result)
}
