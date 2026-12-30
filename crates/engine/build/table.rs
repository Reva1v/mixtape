//! Writes the engine's command table from the session's sources: `generate_handler!` in its
//! `lib.rs` names the commands, their signatures say what each one takes and returns. Used by
//! `build.rs` and, to test it, by `tests/table.rs`. A plain parser: what it does not know
//! stops the build with the command's name, so a new command is never wired up half.

use std::fmt::Write as _;

/// Commands of the plugin the engine does not offer.
const EXCLUDED: &[&str] = &["dev_import_folder"];

/// Cargo features of the session the engine is built without: their commands do not exist here.
const OFF_FEATURES: &[&str] = &["rooms"];

/// Types Tauri fills in by itself. A parameter that names one of them and is not handled
/// below is of a kind the engine cannot supply.
const INJECTED: &[&str] = &[
    "AppHandle",
    "Channel",
    "CommandScope",
    "GlobalScope",
    "Request",
    "Response",
    "Runtime",
    "State",
    "Webview",
    "WebviewWindow",
    "Window",
];

pub struct Table {
    /// The generated Rust source.
    pub code: String,
    /// The commands in it, in the order of `generate_handler!`.
    pub names: Vec<String>,
}

/// `lib` is the session's `lib.rs`; `source` reads the file of a module path (`["commands",
/// "library"]`), `[]` being `lib.rs` itself.
pub fn generate(
    lib: &str,
    source: &dyn Fn(&[&str]) -> Result<String, String>,
) -> Result<Table, String> {
    let mut arms = String::new();
    let mut names = Vec::new();
    for path in handlers(lib)? {
        let mut parts: Vec<&str> = path.split("::").collect();
        let name = parts.pop().unwrap_or_default();
        if EXCLUDED.contains(&name) {
            continue;
        }
        let fail = |why: String| format!("command `{name}`: {why}");
        let text = source(&parts).map_err(&fail)?;
        let command = signature(&text, name).map_err(&fail)?;
        arms.push_str(&arm(&path, name, &command).map_err(&fail)?);
        names.push(name.to_owned());
    }
    let mut list = String::new();
    for n in &names {
        let _ = writeln!(list, "    \"{n}\",");
    }
    let code = format!(
        "/// Every command of the table.\n\
         pub const COMMANDS: &[&str] = &[\n{list}];\n\n\
         /// Calls the command `name` as the plugin's IPC would: the same arguments, value and error.\n\
         #[allow(unused_variables)]\n\
         pub async fn call(app: &AppHandle, name: &str, args: Value, sink: &Sink) -> Result<Value, Value> {{\n    \
         match name {{\n{arms}        \
         _ => Err(Value::String(format!(\"Command {{name}} not found\"))),\n    \
         }}\n}}\n"
    );
    Ok(Table { code, names })
}

/// The paths listed in `generate_handler!`, without the ones behind a feature that is off.
fn handlers(lib: &str) -> Result<Vec<String>, String> {
    let start = lib
        .find("generate_handler![")
        .ok_or("no `generate_handler!` in the session's lib.rs")?
        + "generate_handler![".len();
    let end = start
        + lib[start..]
            .find("])")
            .ok_or("`generate_handler!` is not closed")?;
    let mut out = Vec::new();
    let mut cfg: Option<String> = None;
    for line in without_comments(&lib[start..end]).lines() {
        let mut line = line.trim();
        while line.starts_with("#[") {
            let close = closing(line, 1).ok_or_else(|| format!("unclosed attribute: {line}"))?;
            cfg = Some(line[..=close].to_owned());
            line = line[close + 1..].trim();
        }
        for path in line.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            match cfg.take() {
                None => out.push(path.to_owned()),
                Some(c)
                    if OFF_FEATURES
                        .iter()
                        .any(|f| c == format!("#[cfg(feature = \"{f}\")]")) => {}
                // An excluded command is dropped later whatever guards it.
                Some(_) if EXCLUDED.iter().any(|e| path.ends_with(e)) => {}
                Some(c) => {
                    let name = path.rsplit("::").next().unwrap_or(path);
                    return Err(format!("command `{name}`: unknown guard {c}"));
                }
            }
        }
    }
    Ok(out)
}

struct Command {
    is_async: bool,
    /// `(name, type)` with the whitespace of the type folded.
    params: Vec<(String, String)>,
    returns: String,
    /// Other names the file gives the session (`Session as AppState`).
    session_names: Vec<String>,
}

fn session_names(text: &str) -> Vec<String> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    text.split("Session as ")
        .skip(1)
        .map(|rest| rest.chars().take_while(|c| ident(*c)).collect())
        .collect()
}

/// The signature of the `#[tauri::command]` function `name`.
fn signature(source: &str, name: &str) -> Result<Command, String> {
    let text = without_comments(source);
    let mut at = 0;
    let mut marked = false;
    let mut found = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("#[tauri::command") {
            if !rest.starts_with(']') {
                // `rename_all` and friends change the argument names: not handled.
                marked = false;
                if text[at..]
                    .split_once("fn ")
                    .is_some_and(|(_, f)| is_fn(f, name))
                {
                    return Err(format!("unknown attribute {trimmed}"));
                }
            } else {
                marked = true;
            }
        } else if marked && !trimmed.is_empty() && !trimmed.starts_with("#[") {
            if let Some((before, after)) = line.split_once("fn ")
                && is_fn(after, name)
            {
                found = Some((at + before.len() + 3 + name.len(), before.contains("async")));
                break;
            }
            marked = false;
        }
        at += line.len();
    }
    let (mut i, is_async) = found.ok_or("no `#[tauri::command]` function of that name")?;
    // Lifetimes (`<'_>`) between the name and the parameters.
    i += text[i..].find('(').ok_or("no parameter list")?;
    let close = i + closing(&text[i..], 0).ok_or("unclosed parameter list")?;
    let mut params = Vec::new();
    for param in split_top(&text[i + 1..close]) {
        let (pat, ty) = param
            .split_once(':')
            .ok_or_else(|| format!("unknown kind of parameter `{param}`"))?;
        let pat = pat.trim();
        let pat = pat.strip_prefix("mut ").unwrap_or(pat).trim();
        if pat.is_empty() || !pat.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return Err(format!("unknown kind of parameter `{param}`"));
        }
        let ty = ty.split_whitespace().collect::<Vec<_>>().join(" ");
        params.push((pat.to_owned(), ty));
    }
    let rest = &text[close + 1..];
    let body = rest.find('{').ok_or("no body")?;
    let returns = rest[..body]
        .trim()
        .trim_start_matches("->")
        .trim()
        .to_owned();
    Ok(Command {
        is_async,
        params,
        returns,
        session_names: session_names(&text),
    })
}

fn is_fn(after_fn: &str, name: &str) -> bool {
    after_fn
        .strip_prefix(name)
        .is_some_and(|r| r.starts_with('(') || r.starts_with('<'))
}

/// One `"name" => …` arm.
fn arm(path: &str, name: &str, command: &Command) -> Result<String, String> {
    let mut lets = String::new();
    let mut call = Vec::new();
    // `host_caps` lives in the private root of the session: the host answers it directly.
    if name == "host_caps" {
        return Ok("        \"host_caps\" => Ok(json(&app.state::<HostRef>().0.caps())),\n".into());
    }
    for (i, (pat, ty)) in command.params.iter().enumerate() {
        let key = camel(pat);
        let bare = ty.strip_prefix("tauri::ipc::").unwrap_or(ty);
        let bare = bare.strip_prefix("tauri::").unwrap_or(bare);
        let session = bare == "St<'_>"
            || std::iter::once("Session")
                .chain(command.session_names.iter().map(String::as_str))
                .any(|n| bare == format!("State<'_, Arc<{n}>>"));
        match bare {
            _ if session => {
                call.push("app.state::<Arc<Session>>()".to_owned());
            }
            "State<'_, HostRef>" => call.push("app.state::<HostRef>()".to_owned()),
            "AppHandle" => call.push("app.clone()".to_owned()),
            _ if bare.starts_with("Channel<") => {
                let _ = writeln!(
                    lets,
                    "            let a{i} = channel(&args, \"{name}\", \"{key}\", sink)?;"
                );
                call.push(format!("a{i}"));
            }
            _ if supplied_by_tauri(ty) => {
                return Err(format!("unknown kind of parameter `{pat}: {ty}`"));
            }
            _ => {
                let _ = writeln!(
                    lets,
                    "            let a{i} = arg(&args, \"{name}\", \"{key}\")?;"
                );
                call.push(format!("a{i}"));
            }
        }
    }
    let outer = command
        .returns
        .split('<')
        .next()
        .unwrap_or_default()
        .rsplit("::")
        .next()
        .unwrap_or_default();
    if supplied_by_tauri(&command.returns) {
        return Err(format!("unknown kind of answer `{}`", command.returns));
    }
    let wrap = if matches!(outer, "Result" | "CmdResult") {
        "result"
    } else {
        "value"
    };
    let expr = format!("mixtape_session::{path}({})", call.join(", "));
    let body = if command.is_async {
        format!("            {wrap}({expr}.await)")
    } else {
        // Tauri runs a plain command on the main thread: so does the engine.
        let expr = if command.returns.is_empty() {
            format!("{{ {expr}; value(()) }}")
        } else {
            format!("{wrap}({expr})")
        };
        format!(
            "            let h = app.clone();\n            on_main(app, move || {{ let app = h; {expr} }}).await"
        )
    };
    Ok(format!(
        "        \"{name}\" => {{\n{lets}{body}\n        }}\n"
    ))
}

fn supplied_by_tauri(ty: &str) -> bool {
    ty.starts_with('&')
        || ty.starts_with("impl ")
        || ty.starts_with("dyn ")
        || ty.contains("tauri::")
        || ty
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|ident| INJECTED.contains(&ident))
}

/// Tauri's key of a parameter: `_track_id` → `trackId`.
pub fn camel(name: &str) -> String {
    let mut out = String::new();
    for (i, word) in name.split('_').filter(|w| !w.is_empty()).enumerate() {
        let mut chars = word.chars();
        match chars.next() {
            Some(first) if i > 0 => out.extend(first.to_uppercase()),
            Some(first) => out.extend(first.to_lowercase()),
            None => {}
        }
        out.push_str(chars.as_str());
    }
    out
}

/// Removes `//` comments, leaving string literals alone.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let mut string = false;
        let mut escaped = false;
        let mut cut = None;
        let mut prev = ' ';
        for (i, c) in line.char_indices() {
            match c {
                _ if escaped => escaped = false,
                '\\' if string => escaped = true,
                // A `'"'` character literal does not open a string.
                '"' if prev != '\'' => string = !string,
                '/' if !string && prev == '/' => {
                    cut = Some(i - 1);
                    break;
                }
                _ => {}
            }
            prev = c;
        }
        match cut {
            Some(at) => {
                out.push_str(&line[..at]);
                out.push('\n');
            }
            None => out.push_str(line),
        }
    }
    out
}

/// The bracket closing the one that opens at `open`.
fn closing(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0u32;
    for (i, c) in text.char_indices().skip_while(|(i, _)| *i < open) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits a parameter list at the commas outside every bracket.
fn split_top(list: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    let mut prev = ' ';
    for c in list.chars() {
        match c {
            '<' | '(' | '[' => depth += 1,
            // The `>` of `->` closes nothing.
            '>' if prev == '-' => {}
            '>' | ')' | ']' => depth -= 1,
            _ => {}
        }
        prev = c;
        if c == ',' && depth == 0 {
            out.push(std::mem::take(&mut current));
        } else {
            current.push(c);
        }
    }
    out.push(current);
    out.retain(|p| !p.trim().is_empty());
    out.iter().map(|p| p.trim().to_owned()).collect()
}
