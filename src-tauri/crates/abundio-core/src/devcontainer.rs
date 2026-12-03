//! Reads a project's **dev container** setup (`devcontainer.json`) for a
//! **Container workspace**, and decides which image the container runs: the
//! project's own (its `image`, or its `build` Dockerfile) or the **Default
//! image**.
//!
//! Only part of the dev container format is supported: `image`,
//! `build.dockerfile` / `context` / `args` (and the old top-level
//! `dockerFile` / `context`), `forwardPorts`, `containerEnv`,
//! `postCreateCommand`, `remoteUser` (or `containerUser`). A Compose-based
//! setup (`dockerComposeFile`) falls back to the Default image; Features are
//! skipped. Both are said in the build log (`ImageSource::notes`).
//!
//! The file is JSONC: JSON with `//` and `/* */` comments and trailing
//! commas. Pure except `find`, which looks at the file system.
//!
//! See docs/plans/container-workspaces.md.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

const COMPOSE_NOTE: &str = "Compose-based setups are not supported yet";
const FEATURES_NOTE: &str = "Dev container Features are not supported yet";

/// What Abundio reads from a `devcontainer.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DevContainer {
    pub image: Option<String>,
    pub build: Option<Build>,
    pub forward_ports: Vec<u16>,
    pub container_env: BTreeMap<String, String>,
    /// The command to run once after the container is made, as argv.
    pub post_create_command: Option<Vec<String>>,
    pub remote_user: Option<String>,
    /// Parts of the file Abundio does not support, each a sentence for the
    /// build log.
    pub unsupported: Vec<String>,
}

/// A dev container's `build` section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Build {
    /// Relative to the `devcontainer.json`'s folder (see `build_paths`).
    pub dockerfile: String,
    /// Relative to the `devcontainer.json`'s folder; `None` means that folder.
    pub context: Option<String>,
    pub args: BTreeMap<String, String>,
}

/// Which image a Container workspace runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSource {
    /// The project's own dev container: `dev.build` when there is one, else
    /// `dev.image`.
    Project { dev: DevContainer },
    /// The Default image. `reason` says why a project setup was not used;
    /// `None` when the project has none.
    Default { reason: Option<String> },
}

impl ImageSource {
    /// Lines for the build log saying where the image comes from and what
    /// was left out.
    pub fn notes(&self) -> Vec<String> {
        match self {
            ImageSource::Default { reason: None } => vec!["Using the Default image".to_string()],
            ImageSource::Default { reason: Some(reason) } => {
                vec![format!("{reason}; using the Default image")]
            }
            ImageSource::Project { dev } => {
                let mut out = Vec::new();
                match (&dev.build, &dev.image) {
                    (Some(build), _) => out.push(format!("Building the project's dev container ({})", build.dockerfile)),
                    (None, Some(image)) => out.push(format!("Using the project's dev container image {image}")),
                    (None, None) => {}
                }
                for note in &dev.unsupported {
                    out.push(format!("{note}; skipped"));
                }
                out
            }
        }
    }
}

/// The project's `devcontainer.json`: `.devcontainer/devcontainer.json`,
/// else `.devcontainer.json`.
pub fn find(root: &Path) -> Option<PathBuf> {
    [root.join(".devcontainer").join("devcontainer.json"), root.join(".devcontainer.json")]
        .into_iter()
        .find(|p| p.is_file())
}

/// Reads a `devcontainer.json` (JSONC). Fields of the wrong type are
/// ignored; only unreadable JSON is an error.
pub fn parse(text: &str) -> Result<DevContainer, String> {
    let json = strip_trailing_commas(&strip_comments(text));
    let value: Value = serde_json::from_str(&json).map_err(|e| format!("devcontainer.json is not valid JSON: {e}"))?;
    let obj = value.as_object().ok_or("devcontainer.json is not a JSON object")?;

    let string = |key: &str| obj.get(key).and_then(Value::as_str).map(str::to_string);

    let build = match obj.get("build").and_then(Value::as_object) {
        Some(b) => b.get("dockerfile").or_else(|| b.get("dockerFile")).and_then(Value::as_str).map(|dockerfile| Build {
            dockerfile: dockerfile.to_string(),
            context: b.get("context").and_then(Value::as_str).map(str::to_string),
            args: string_map(b.get("args")),
        }),
        // The old form: `dockerFile` and `context` at the top level.
        None => string("dockerFile").map(|dockerfile| Build { dockerfile, context: string("context"), args: BTreeMap::new() }),
    };

    let forward_ports = obj
        .get("forwardPorts")
        .and_then(Value::as_array)
        .map(|ports| ports.iter().filter_map(port_of).collect())
        .unwrap_or_default();

    let mut unsupported = Vec::new();
    if obj.contains_key("dockerComposeFile") {
        unsupported.push(COMPOSE_NOTE.to_string());
    }
    if obj.get("features").and_then(Value::as_object).is_some_and(|f| !f.is_empty()) {
        unsupported.push(FEATURES_NOTE.to_string());
    }

    Ok(DevContainer {
        image: string("image"),
        build,
        forward_ports,
        container_env: string_map(obj.get("containerEnv")),
        post_create_command: obj.get("postCreateCommand").and_then(command_of),
        remote_user: string("remoteUser").or_else(|| string("containerUser")),
        unsupported,
    })
}

/// Picks the image: `dc` is `None` when the project has no
/// `devcontainer.json`, `Some(Err)` when it could not be read.
pub fn choose(dc: Option<Result<DevContainer, String>>) -> ImageSource {
    match dc {
        None => ImageSource::Default { reason: None },
        Some(Err(e)) => ImageSource::Default { reason: Some(e) },
        Some(Ok(dev)) => {
            if dev.unsupported.iter().any(|n| n == COMPOSE_NOTE) {
                ImageSource::Default { reason: Some(COMPOSE_NOTE.to_string()) }
            } else if dev.image.is_none() && dev.build.is_none() {
                ImageSource::Default { reason: Some("devcontainer.json names no image or Dockerfile".to_string()) }
            } else {
                ImageSource::Project { dev }
            }
        }
    }
}

/// The Dockerfile and build context of `build`, each relative to the
/// folder `json_path` is in (an absolute one is kept). `..` is resolved
/// without looking at the disk.
pub fn build_paths(json_path: &Path, build: &Build) -> (PathBuf, PathBuf) {
    let dir = json_path.parent().unwrap_or(Path::new(""));
    let dockerfile = normalise(&dir.join(&build.dockerfile));
    let context = normalise(&dir.join(build.context.as_deref().unwrap_or(".")));
    (dockerfile, context)
}

/// `a/./b/../c` → `a/c`, by text alone.
fn normalise(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// A `forwardPorts` entry: a number, `"3000"` or `"host:3000"`.
fn port_of(v: &Value) -> Option<u16> {
    match v {
        Value::Number(n) => n.as_u64().and_then(|n| u16::try_from(n).ok()).filter(|p| *p != 0),
        Value::String(s) => s.rsplit(':').next()?.trim().parse::<u16>().ok().filter(|p| *p != 0),
        _ => None,
    }
}

/// An object of strings (numbers and booleans are written out as text).
fn string_map(v: Option<&Value>) -> BTreeMap<String, String> {
    let Some(obj) = v.and_then(Value::as_object) else {
        return BTreeMap::new();
    };
    obj.iter()
        .filter_map(|(k, v)| {
            let v = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => return None,
            };
            Some((k.clone(), v))
        })
        .collect()
}

/// `postCreateCommand` as argv: a string runs through `sh -c`, an array is
/// argv already, an object's commands run one after the other.
fn command_of(v: &Value) -> Option<Vec<String>> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(sh_c(s.clone())),
        Value::Array(a) => {
            let argv: Vec<String> = a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
            (!argv.is_empty() && argv.len() == a.len()).then_some(argv)
        }
        Value::Object(o) => {
            let parts: Vec<String> = o
                .values()
                .filter_map(|v| match v {
                    Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
                    Value::Array(a) => {
                        let words: Option<Vec<String>> = a.iter().map(|x| x.as_str().map(sh_quote)).collect();
                        words.filter(|w| !w.is_empty()).map(|w| w.join(" "))
                    }
                    _ => None,
                })
                .collect();
            (!parts.is_empty()).then(|| sh_c(parts.join(" && ")))
        }
        _ => None,
    }
}

fn sh_c(script: String) -> Vec<String> {
    vec!["sh".to_string(), "-c".to_string(), script]
}

/// One word for `sh`, single-quoted.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Drops `//` and `/* */` comments outside strings. Newlines inside
/// comments are kept so JSON error positions still point at the right line.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut prev = ' ';
                for c in chars.by_ref() {
                    if prev == '*' && c == '/' {
                        break;
                    }
                    if c == '\n' {
                        out.push('\n');
                    }
                    prev = c;
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// Drops a comma that has only whitespace between it and a `}` or `]`
/// (comments are already gone).
fn strip_trailing_commas(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_string {
            out.push(c);
            if c == '\\' {
                if let Some(&next) = chars.get(i + 1) {
                    out.push(next);
                    i += 1;
                }
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
            out.push(c);
        } else if c == ',' {
            let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
            if !matches!(next, Some('}') | Some(']')) {
                out.push(c);
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_comments_but_not_inside_strings() {
        let text = r#"{
            // a comment
            "image": "mcr.microsoft.com/devcontainers/base:bookworm", /* inline */
            "url": "https://example.com//x", // trailing
            "esc": "a \" // still string",
            /* multi
               line */
            "remoteUser": "vscode",
        }"#;
        let dc = parse(text).unwrap();
        assert_eq!(dc.image.as_deref(), Some("mcr.microsoft.com/devcontainers/base:bookworm"));
        assert_eq!(dc.remote_user.as_deref(), Some("vscode"));
    }

    #[test]
    fn strip_comments_keeps_string_contents_exactly() {
        let s = strip_comments(r#"{"a": "x/*y*/z", "b": "c\\"} // done"#);
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["a"], "x/*y*/z");
        assert_eq!(v["b"], "c\\");
    }

    #[test]
    fn trailing_commas_in_arrays_and_objects() {
        let dc = parse(r#"{"image": "x", "forwardPorts": [3000, 8080, ], "containerEnv": {"A": "1",},}"#).unwrap();
        assert_eq!(dc.forward_ports, vec![3000, 8080]);
        assert_eq!(dc.container_env.get("A").map(String::as_str), Some("1"));
    }

    #[test]
    fn a_comma_inside_a_string_before_a_brace_is_kept() {
        let dc = parse(r#"{"image": "a, }"}"#).unwrap();
        assert_eq!(dc.image.as_deref(), Some("a, }"));
    }

    #[test]
    fn invalid_json_is_an_error() {
        assert!(parse("{ not json").is_err());
        assert!(parse("[1, 2]").is_err());
    }

    #[test]
    fn reads_build() {
        let dc = parse(r#"{"build": {"dockerfile": "Dockerfile", "context": "..", "args": {"V": "1", "N": 2}}}"#).unwrap();
        let b = dc.build.unwrap();
        assert_eq!(b.dockerfile, "Dockerfile");
        assert_eq!(b.context.as_deref(), Some(".."));
        assert_eq!(b.args.get("V").map(String::as_str), Some("1"));
        assert_eq!(b.args.get("N").map(String::as_str), Some("2"));
    }

    #[test]
    fn reads_the_old_top_level_dockerfile() {
        let dc = parse(r#"{"dockerFile": "Dockerfile.dev", "context": "."}"#).unwrap();
        assert_eq!(dc.build, Some(Build { dockerfile: "Dockerfile.dev".into(), context: Some(".".into()), args: BTreeMap::new() }));
    }

    #[test]
    fn build_without_dockerfile_is_no_build() {
        let dc = parse(r#"{"build": {"context": "."}}"#).unwrap();
        assert_eq!(dc.build, None);
    }

    #[test]
    fn forward_ports_take_numbers_and_strings() {
        let dc = parse(r#"{"forwardPorts": [3000, "5432", "db:5433", "nope", 0, 70000, true]}"#).unwrap();
        assert_eq!(dc.forward_ports, vec![3000, 5432, 5433]);
    }

    #[test]
    fn post_create_command_forms() {
        let s = parse(r#"{"postCreateCommand": "npm ci && npm run build"}"#).unwrap();
        assert_eq!(s.post_create_command, Some(vec!["sh".into(), "-c".into(), "npm ci && npm run build".into()]));

        let a = parse(r#"{"postCreateCommand": ["pip", "install", "-e", "."]}"#).unwrap();
        assert_eq!(a.post_create_command, Some(vec!["pip".into(), "install".into(), "-e".into(), ".".into()]));

        let o = parse(r#"{"postCreateCommand": {"a": "npm ci", "b": ["echo", "it's done"]}}"#).unwrap();
        assert_eq!(o.post_create_command, Some(vec!["sh".into(), "-c".into(), r#"npm ci && 'echo' 'it'\''s done'"#.into()]));

        let empty = parse(r#"{"postCreateCommand": ""}"#).unwrap();
        assert_eq!(empty.post_create_command, None);
    }

    #[test]
    fn container_user_stands_in_for_remote_user() {
        assert_eq!(parse(r#"{"containerUser": "node"}"#).unwrap().remote_user.as_deref(), Some("node"));
        assert_eq!(parse(r#"{"containerUser": "node", "remoteUser": "dev"}"#).unwrap().remote_user.as_deref(), Some("dev"));
    }

    #[test]
    fn flags_compose_and_features() {
        let dc = parse(r#"{"dockerComposeFile": "compose.yml", "service": "app", "features": {"ghcr.io/x/y:1": {}}}"#).unwrap();
        assert_eq!(dc.unsupported, vec![COMPOSE_NOTE.to_string(), FEATURES_NOTE.to_string()]);
        let none = parse(r#"{"image": "x", "features": {}}"#).unwrap();
        assert!(none.unsupported.is_empty());
    }

    #[test]
    fn choose_without_a_file_is_the_default_image() {
        assert_eq!(choose(None), ImageSource::Default { reason: None });
        assert_eq!(choose(None).notes(), vec!["Using the Default image".to_string()]);
    }

    #[test]
    fn choose_with_an_unreadable_file_says_why() {
        let src = choose(Some(Err("bad".into())));
        assert_eq!(src, ImageSource::Default { reason: Some("bad".into()) });
        assert_eq!(src.notes(), vec!["bad; using the Default image".to_string()]);
    }

    #[test]
    fn choose_compose_falls_back() {
        let src = choose(Some(parse(r#"{"dockerComposeFile": "c.yml", "image": "x"}"#)));
        assert_eq!(src, ImageSource::Default { reason: Some(COMPOSE_NOTE.into()) });
    }

    #[test]
    fn choose_with_no_image_or_build_falls_back() {
        let src = choose(Some(parse(r#"{"forwardPorts": [3000]}"#)));
        assert!(matches!(src, ImageSource::Default { reason: Some(_) }));
    }

    #[test]
    fn choose_features_alone_keeps_the_project_and_says_they_are_skipped() {
        let src = choose(Some(parse(r#"{"image": "node:22", "features": {"a": {}}}"#)));
        let ImageSource::Project { ref dev } = src else { panic!("{src:?}") };
        assert_eq!(dev.image.as_deref(), Some("node:22"));
        assert_eq!(
            src.notes(),
            vec!["Using the project's dev container image node:22".to_string(), format!("{FEATURES_NOTE}; skipped")]
        );
    }

    #[test]
    fn choose_build_says_so() {
        let src = choose(Some(parse(r#"{"build": {"dockerfile": "Dockerfile"}}"#)));
        assert_eq!(src.notes(), vec!["Building the project's dev container (Dockerfile)".to_string()]);
    }

    #[test]
    fn build_paths_are_relative_to_the_json() {
        let json = Path::new("/p/.devcontainer/devcontainer.json");
        let b = Build { dockerfile: "Dockerfile".into(), context: Some("..".into()), args: BTreeMap::new() };
        assert_eq!(build_paths(json, &b), (PathBuf::from("/p/.devcontainer/Dockerfile"), PathBuf::from("/p")));

        let b = Build { dockerfile: "../docker/Dev.Dockerfile".into(), context: None, args: BTreeMap::new() };
        assert_eq!(build_paths(json, &b), (PathBuf::from("/p/docker/Dev.Dockerfile"), PathBuf::from("/p/.devcontainer")));

        let top = Path::new("/p/.devcontainer.json");
        let b = Build { dockerfile: "Dockerfile".into(), context: None, args: BTreeMap::new() };
        assert_eq!(build_paths(top, &b), (PathBuf::from("/p/Dockerfile"), PathBuf::from("/p")));
    }

    #[test]
    fn find_prefers_the_folder_form() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find(dir.path()), None);
        std::fs::write(dir.path().join(".devcontainer.json"), "{}").unwrap();
        assert_eq!(find(dir.path()), Some(dir.path().join(".devcontainer.json")));
        std::fs::create_dir(dir.path().join(".devcontainer")).unwrap();
        std::fs::write(dir.path().join(".devcontainer").join("devcontainer.json"), "{}").unwrap();
        assert_eq!(find(dir.path()), Some(dir.path().join(".devcontainer").join("devcontainer.json")));
    }
}
