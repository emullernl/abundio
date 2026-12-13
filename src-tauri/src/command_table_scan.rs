//! The command table (`commands.json`, ADR-0089) and this crate's own Tauri
//! commands say the same: the `desktop` and `ownCommand` sections hold
//! exactly the registered commands, with the arguments each function takes.
//! Tauri keeps neither list where a test can ask for it, so this reads the
//! source. The host handler's commands are checked in `host_api.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::background_spawn_scan::{code_only, rust_files};

/// Parameters Tauri fills in itself: not arguments of the call.
const FILLED_IN: &[&str] = &["AppHandle", "State", "Webview", "WebviewWindow", "Window"];

/// `pty_id` as the Window names it: `ptyId`.
fn camel(name: &str) -> String {
    let mut words = name.trim_start_matches('_').split('_');
    let first = words.next().unwrap_or_default().to_string();
    words.fold(first, |out, w| out + &w[..1].to_uppercase() + &w[1..])
}

/// `text` up to the bracket that closes the one before it.
fn until_closed(text: &str) -> &str {
    let mut depth = 1;
    for (i, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return &text[..i];
        }
    }
    text
}

/// A parameter list at its top-level commas.
fn params(list: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0, 0);
    for (i, c) in list.char_indices() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&list[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&list[start..]);
    out.into_iter().map(str::trim).filter(|p| !p.is_empty()).collect()
}

/// Every `#[tauri::command]` in code-only `code`, with its arguments as the
/// table writes them (`baseBranch?` for an `Option`).
fn commands_in(code: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut out = BTreeMap::new();
    for after in code.split("#[tauri::command").skip(1) {
        assert!(after.starts_with(']'), "an option on #[tauri::command] may rename arguments: teach this scan about it");
        let (_, f) = after.split_once("fn ").expect("a function");
        let (name, rest) = f.split_once('(').expect("its parameters");
        let name = name.split('<').next().unwrap().trim();
        let args = params(until_closed(rest))
            .into_iter()
            .filter_map(|p| {
                let (arg, ty) = p.split_once(':')?;
                let ty = ty.trim().trim_start_matches("tauri::");
                let head = ty.split(['<', ' ']).next().unwrap();
                let optional = if head == "Option" { "?" } else { "" };
                (!FILLED_IN.contains(&head)).then(|| format!("{}{optional}", camel(arg.trim())))
            })
            .collect();
        assert!(out.insert(name.to_string(), args).is_none(), "{name}: two #[tauri::command] functions");
    }
    out
}

/// The commands `generate_handler!` registers.
fn registered() -> BTreeSet<String> {
    let code = code_only(include_str!("lib.rs"));
    let (_, list) = code.split_once("generate_handler![").expect("the handler list");
    until_closed(list)
        .split(',')
        .filter_map(|path| path.trim().rsplit("::").next())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

#[test]
fn the_table_declares_every_tauri_command_and_its_arguments() {
    let table: serde_json::Value =
        serde_json::from_str(include_str!("../crates/abundio-core/commands.json")).unwrap();
    let declared: BTreeMap<String, BTreeSet<String>> = ["desktop", "ownCommand"]
        .iter()
        .flat_map(|s| table[s].as_object().unwrap())
        // A plugin's command (`plugin:app|version`) is not ours to register.
        .filter(|(name, _)| !name.starts_with("plugin:"))
        .map(|(name, entry)| {
            let args = entry["args"].as_object().map(|a| a.keys().cloned().collect()).unwrap_or_default();
            (name.clone(), args)
        })
        .collect();

    let registered = registered();
    assert!(registered.len() > 40, "only {} commands found", registered.len());
    let names: BTreeSet<String> = declared.keys().cloned().collect();
    let differ: Vec<_> = registered.symmetric_difference(&names).collect();
    assert!(differ.is_empty(), "only registered, or only in commands.json: {differ:?}");

    let mut files = Vec::new();
    rust_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let mut found = BTreeMap::new();
    for file in files {
        for (name, args) in commands_in(&code_only(&std::fs::read_to_string(file).unwrap())) {
            // Two of one name would leave which one is checked to chance.
            assert!(!found.contains_key(&name), "{name}: two #[tauri::command] functions");
            found.insert(name, args);
        }
    }
    for (name, says) in declared {
        let takes = found.get(&name).unwrap_or_else(|| panic!("{name}: no #[tauri::command] function found"));
        assert_eq!(&says, takes, "{name}: what commands.json declares, and what the function takes");
    }
}

#[test]
fn the_scan_reads_names_optional_and_filled_in_parameters() {
    let code = code_only(
        r#"
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn open_it<R: Runtime>(
    app: tauri::AppHandle<R>, window: Window, // the caller
    store: State<'_, Arc<Store>>,
    file_path: String,
    sizes: HashMap<String, (u16, u16)>,
    base_branch: Option<String>,
) -> Result<(), String> {}
#[tauri::command]
pub fn nothing() {}
"#,
    );
    let found = commands_in(&code);
    let args: Vec<&str> = found["open_it"].iter().map(String::as_str).collect();
    assert_eq!(args, ["baseBranch?", "filePath", "sizes"]);
    assert!(found["nothing"].is_empty());
}
