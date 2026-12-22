//! A Workspace's note as Markdown-like text for Agents (ADR-0056), and an
//! Agent's text back as the editor's document: `notes read`, `append`,
//! `write` and `edit`. Pure.
//!
//! The Window has the same rules in `src/lib/notesText.ts`, for a note with
//! unsaved typing in its open editor. Both are held to the cases in
//! `src/lib/__tests__/fixtures/notesText.json`; change them together and run
//! `UPDATE_NOTES_TEXT=1 npx vitest run src/lib/__tests__/notesTextParity.test.ts`.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Value};

fn list(v: Option<&Value>) -> &[Value] {
    v.and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn kind(n: &Value) -> &str {
    n.get("type").and_then(Value::as_str).unwrap_or("")
}

/// A stored note as a document; an empty or damaged one is a blank page.
pub fn parse(content: &str) -> Value {
    serde_json::from_str::<Value>(content).ok().filter(|v| v.is_object() || v.is_array()).unwrap_or_else(|| {
        json!({ "type": "doc", "content": [{ "type": "paragraph" }] })
    })
}

// ── A document as text ──

fn inline(nodes: &[Value]) -> String {
    let mut out = String::new();
    for n in nodes {
        match kind(n) {
            "hardBreak" => out.push('\n'),
            "text" => {
                let mut t = n.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                let has = |mark: &str| list(n.get("marks")).iter().any(|m| kind(m) == mark);
                for (mark, d) in [("strike", "~~"), ("italic", "*"), ("bold", "**")] {
                    if has(mark) {
                        t = format!("{d}{t}{d}");
                    }
                }
                out.push_str(&t);
            }
            _ => {}
        }
    }
    out
}

fn blocks(nodes: &[Value], indent: &str, out: &mut Vec<String>) {
    for n in nodes {
        match kind(n) {
            "paragraph" => {
                out.push(format!("{indent}{}", inline(list(n.get("content"))).replace('\n', &format!("\n{indent}"))))
            }
            "bulletList" | "taskList" => {
                for item in list(n.get("content")) {
                    let ticked = item.pointer("/attrs/checked").and_then(Value::as_bool).unwrap_or(false);
                    let mark = match (kind(item), ticked) {
                        ("taskItem", true) => "[x] ",
                        ("taskItem", false) => "[ ] ",
                        _ => "",
                    };
                    let content = list(item.get("content"));
                    let head = match content.first() {
                        Some(p) if kind(p) == "paragraph" => inline(list(p.get("content"))),
                        _ => String::new(),
                    };
                    out.push(format!("{indent}- {mark}{head}"));
                    blocks(content.get(1..).unwrap_or(&[]), &format!("{indent}  "), out);
                }
            }
            _ => blocks(list(n.get("content")), indent, out),
        }
    }
}

/// The note as text: one line per paragraph or list item, nested items
/// indented by two spaces.
pub fn to_text(doc: &Value) -> String {
    static GAPS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").expect("a valid pattern"));
    let mut out = Vec::new();
    blocks(list(doc.get("content")), "", &mut out);
    GAPS.replace_all(&out.join("\n"), "\n\n").trim().to_string()
}

// ── Text as a document ──

fn text_node(text: &str, marks: &[&str]) -> Value {
    if marks.is_empty() {
        return json!({ "type": "text", "text": text });
    }
    json!({ "type": "text", "text": text, "marks": marks.iter().map(|m| json!({ "type": m })).collect::<Vec<_>>() })
}

/// `**bold**`, `*italic*` and `~~strike~~` back into marks. A delimiter with
/// no closing one later on stays as typed.
fn parse_inline(text: &str) -> Vec<Value> {
    const DELIMS: [(&str, &str); 3] = [("**", "bold"), ("~~", "strike"), ("*", "italic")];
    let mut out = Vec::new();
    let mut active: Vec<&str> = Vec::new();
    let mut buf = String::new();
    let flush = |buf: &mut String, active: &[&str], out: &mut Vec<Value>| {
        if !buf.is_empty() {
            let mut marks = active.to_vec();
            marks.sort_unstable();
            out.push(text_node(buf, &marks));
            buf.clear();
        }
    };
    let mut rest = text;
    'outer: while let Some(c) = rest.chars().next() {
        for (d, mark) in DELIMS {
            let Some(after) = rest.strip_prefix(d) else { continue };
            if let Some(at) = active.iter().position(|m| *m == mark) {
                flush(&mut buf, &active, &mut out);
                active.remove(at);
                rest = after;
                continue 'outer;
            }
            // Closed later on, with something in between.
            let mut inside = after.chars();
            if inside.next().is_some() && inside.as_str().contains(d) {
                flush(&mut buf, &active, &mut out);
                active.push(mark);
                rest = after;
                continue 'outer;
            }
        }
        buf.push(c);
        rest = &rest[c.len_utf8()..];
    }
    flush(&mut buf, &active, &mut out);
    out
}

fn paragraph(text: &str) -> Value {
    let content = parse_inline(text);
    if content.is_empty() {
        json!({ "type": "paragraph" })
    } else {
        json!({ "type": "paragraph", "content": content })
    }
}

enum LineKind {
    Task(bool),
    Bullet,
    Paragraph,
}

struct Line {
    depth: usize,
    kind: LineKind,
    text: String,
}

fn lines(text: &str) -> Vec<Line> {
    static ITEM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^( *)[-*]\s+(?:\[( |x|X)\]\s+)?(.*)$").expect("a valid pattern"));
    static TASK_BOX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^( *)[-*]\s+\[( |x|X)\]\s").expect("a valid pattern"));
    let mut out = Vec::new();
    // A line may nest at most one level below the item before it.
    let mut deepest = 0;
    for raw in text.split('\n').filter(|l| !l.trim().is_empty()) {
        let spaces = raw.len() - raw.trim_start_matches(' ').len();
        let depth = (spaces / 2).min(deepest);
        match ITEM.captures(raw) {
            Some(item) => {
                let kind = if TASK_BOX.is_match(raw) {
                    LineKind::Task(item.get(2).is_some_and(|m| m.as_str() != " "))
                } else {
                    LineKind::Bullet
                };
                out.push(Line { depth, kind, text: item[3].trim().to_string() });
                deepest = depth + 1;
            }
            None => {
                out.push(Line { depth, kind: LineKind::Paragraph, text: raw.trim().to_string() });
                deepest = depth;
            }
        }
    }
    out
}

fn push_item(nodes: &mut Vec<Value>, list_type: &str, attrs: Option<&Value>, item: Value) {
    if let Some(last) = nodes.last_mut().filter(|n| kind(n) == list_type) {
        if let Some(content) = last.get_mut("content").and_then(Value::as_array_mut) {
            content.push(item);
            return;
        }
    }
    let mut node = json!({ "type": list_type, "content": [item] });
    if let Some(attrs) = attrs {
        node["attrs"] = attrs.clone();
    }
    nodes.push(node);
}

fn build(lines: &[Line], at: &mut usize, depth: usize) -> Vec<Value> {
    let mut nodes = Vec::new();
    while let Some(l) = lines.get(*at).filter(|l| l.depth >= depth) {
        *at += 1;
        let (list_type, mut item) = match l.kind {
            LineKind::Paragraph => {
                nodes.push(paragraph(&l.text));
                continue;
            }
            LineKind::Task(checked) => (
                "taskList",
                json!({ "type": "taskItem", "attrs": { "checked": checked }, "content": [paragraph(&l.text)] }),
            ),
            LineKind::Bullet => ("bulletList", json!({ "type": "listItem", "content": [paragraph(&l.text)] })),
        };
        let nested = build(lines, at, depth + 1);
        if let Some(content) = item["content"].as_array_mut() {
            content.extend(nested);
        }
        push_item(&mut nodes, list_type, None, item);
    }
    nodes
}

/// An Agent's text as editor nodes: `- [ ] ` lines a task list, `- ` lines a
/// bullet list, other lines paragraphs; blank lines are dropped.
fn to_blocks(text: &str) -> Vec<Value> {
    build(&lines(text), &mut 0, 0)
}

fn as_doc(nodes: Vec<Value>) -> Value {
    json!({ "type": "doc", "content": if nodes.is_empty() { vec![json!({ "type": "paragraph" })] } else { nodes } })
}

/// `notes write`: the whole note from an Agent's text.
pub fn write(text: &str) -> Value {
    as_doc(to_blocks(text))
}

/// `notes append`: `text` at the end, `byline` in bold before it. A blank
/// note is replaced rather than kept as an empty first line.
pub fn append(doc: &Value, text: &str, byline: &str) -> Value {
    let mut nodes = to_blocks(text);
    let sign = text_node(&format!("{byline}:"), &["bold"]);
    match nodes.first_mut().filter(|n| kind(n) == "paragraph") {
        Some(first) => {
            let mut content = vec![sign, text_node(" ", &[])];
            content.extend(list(first.get("content")).iter().cloned());
            first["content"] = Value::Array(content);
        }
        None => nodes.insert(0, json!({ "type": "paragraph", "content": [sign] })),
    }
    let existing = list(doc.get("content"));
    let blank = match existing {
        [] => true,
        [only] => kind(only) == "paragraph" && list(only.get("content")).is_empty(),
        _ => false,
    };
    let mut all = if blank { Vec::new() } else { existing.to_vec() };
    all.extend(nodes);
    json!({ "type": "doc", "content": all })
}

// ── notes edit ──

/// One editable piece of a note: a top-level paragraph, or one item of a
/// top-level list with what is nested under it.
struct Unit {
    node: Value,
    list: Option<(String, Option<Value>)>,
}

fn to_units(nodes: &[Value]) -> Vec<Unit> {
    let mut out = Vec::new();
    for n in nodes {
        if matches!(kind(n), "bulletList" | "taskList") {
            let of = (kind(n).to_string(), n.get("attrs").cloned());
            out.extend(list(n.get("content")).iter().map(|item| Unit { node: item.clone(), list: Some(of.clone()) }));
        } else {
            out.push(Unit { node: n.clone(), list: None });
        }
    }
    out
}

fn from_units(units: impl Iterator<Item = Unit>) -> Vec<Value> {
    let mut out = Vec::new();
    for u in units {
        match u.list {
            Some((list_type, attrs)) => push_item(&mut out, &list_type, attrs.as_ref(), u.node),
            None => out.push(u.node),
        }
    }
    out
}

fn unit_text(u: &Unit) -> String {
    let node = match &u.list {
        Some((list_type, _)) => json!({ "type": list_type, "content": [u.node] }),
        None => u.node.clone(),
    };
    let mut out = Vec::new();
    blocks(&[node], "", &mut out);
    out.join("\n")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditRefusal {
    NotFound,
    Ambiguous,
}

/// `notes edit`: replace the one place `old` appears in the note's text.
/// Only the paragraphs and list items the match touches are rebuilt from
/// text; the rest of the note keeps what text cannot express.
pub fn edit(doc: &Value, old: &str, new: &str) -> Result<Value, EditRefusal> {
    let mut units = to_units(list(doc.get("content")));
    let texts: Vec<String> = units.iter().map(unit_text).collect();
    let full = texts.join("\n");
    let at = full.find(old).ok_or(EditRefusal::NotFound)?;
    let next = at + full[at..].chars().next().map_or(0, char::len_utf8);
    if full[next..].contains(old) {
        return Err(EditRefusal::Ambiguous);
    }
    let end = at + old.len();
    let (mut first, mut last, mut start, mut first_start, mut unit_end) = (0, 0, 0, 0, 0);
    for (k, t) in texts.iter().enumerate() {
        if start <= at {
            (first, first_start) = (k, start);
        }
        if start < end {
            (last, unit_end) = (k, start + t.len());
        }
        start += t.len() + 1;
    }
    let rest_start = end.min(unit_end);
    let rebuilt = format!("{}{new}{}", &full[first_start..at], &full[rest_start..unit_end]);
    let after = units.split_off((last + 1).min(units.len()));
    units.truncate(first);
    Ok(as_doc(from_units(units.into_iter().chain(to_units(&to_blocks(&rebuilt))).chain(after))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases the Window's `notesText.ts` is held to as well.
    #[test]
    fn reads_and_writes_notes_as_the_window_does() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../../../src/lib/__tests__/fixtures/notesText.json")).unwrap();
        assert!(cases.len() > 20, "{} cases", cases.len());
        for c in &cases {
            let s = |k: &str| c[k].as_str().unwrap_or("");
            let got = match s("op") {
                "read" => json!(to_text(&c["doc"])),
                "write" => write(s("text")),
                "append" => append(&c["doc"], s("text"), s("byline")),
                "edit" => match edit(&c["doc"], s("old"), s("new")) {
                    Ok(doc) => doc,
                    Err(EditRefusal::NotFound) => json!("not_found"),
                    Err(EditRefusal::Ambiguous) => json!("ambiguous"),
                },
                other => panic!("no such op {other}"),
            };
            assert_eq!(got, c["expected"], "{c}");
        }
    }

    #[test]
    fn a_damaged_note_reads_as_blank() {
        assert_eq!(to_text(&parse("")), "");
        assert_eq!(to_text(&parse("{nope")), "");
        assert_eq!(to_text(&append(&parse(""), "hi", "Claude 1")), "**Claude 1:** hi");
    }
}
