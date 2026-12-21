//! The Agents that keep their sessions in SQLite databases: OpenCode 2.x and
//! Antigravity. Opened read-only while the Agent may be writing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};

use super::readers::entries;
use super::{count, count_or_0, safe_id, Found, SessionRef, Unknown, Window};
use crate::container_files::HostHome;

fn open(path: &Path) -> Result<Connection, Unknown> {
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Err("the session database is not there".into());
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let wal = path.with_extension(format!("{}-wal", path.extension().and_then(|e| e.to_str()).unwrap_or_default()));
    let conn = if wal.exists() || !in_wal_mode(path) {
        Connection::open_with_flags(path, flags)
    } else {
        // In WAL mode and without its `-wal` file: nobody has it open, so all
        // of it is in this file. SQLite would
        // leave its `-wal` and `-shm` files behind in the Agent's folder, or
        // refuse when it cannot make them; `immutable` needs neither.
        let uri = url_path(path).ok_or("the database's path is not text")?;
        Connection::open_with_flags(uri, flags | OpenFlags::SQLITE_OPEN_URI)
    }
    .map_err(sql)?;
    conn.busy_timeout(Duration::from_secs(2)).map_err(sql)?;
    Ok(conn)
}

/// Bytes 18 and 19 of a database file: 2 for write-ahead logging.
fn in_wal_mode(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 20];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head[18..] == [2, 2]
}

/// `path` as a SQLite URI that promises nobody writes to it.
fn url_path(path: &Path) -> Option<String> {
    let text = path.to_str()?.replace('\\', "/").replace('%', "%25").replace('?', "%3f").replace('#', "%23");
    let slash = if text.starts_with('/') { "" } else { "/" };
    Some(format!("file:{slash}{text}?immutable=1"))
}

fn sql(e: rusqlite::Error) -> Unknown {
    format!("database: {e}")
}

/// OpenCode 2.x: one database for every session, a row per message. A
/// Subagent is a session with a `parent_id`. A call belongs to the Turn it
/// was done in: it can begin before the hook that says the Turn began is here.
pub fn opencode(home: &HostHome, session: &SessionRef, window: Window) -> Result<Found, Unknown> {
    let conn = open(&home.home.join(".local/share/opencode/opencode.db"))?;
    let mut rows = conn
        .prepare(
            "WITH RECURSIVE family(id) AS (
                 SELECT id FROM session_v2 WHERE id = ?1
                 UNION SELECT s.id FROM session_v2 s JOIN family f ON s.parent_id = f.id
             )
             SELECT data FROM (
                 SELECT m.data, COALESCE(json_extract(m.data, '$.time.completed'), m.time_created) AS done
                 FROM session_message m JOIN family f ON m.session_id = f.id
                 WHERE m.type = 'assistant'
             ) WHERE done >= ?2 AND done < ?3",
        )
        .map_err(sql)?;
    let range = (&session.id, window.since, window.until.unwrap_or(i64::MAX));
    let rows = rows
        .query_map(range, |r| r.get::<_, String>(0))
        .map_err(sql)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql)?;
    let mut found = Found::default();
    for row in rows {
        let message: Value = serde_json::from_str(&row).map_err(|e| e.to_string())?;
        let Some(tokens) = message.get("tokens").filter(|t| t.is_object()) else {
            // It failed before the model answered.
            if message["finish"] == "error" || message["error"].is_object() {
                continue;
            }
            return Err("a message without counts".into());
        };
        let cache = &tokens["cache"];
        let numbers = [
            count(tokens, "input")?,
            count_or_0(cache, "write")?,
            count_or_0(cache, "read")?,
            // OpenCode keeps thinking apart from the visible output.
            count(tokens, "output")? + count_or_0(tokens, "reasoning")?,
        ];
        found.add(message["model"]["id"].as_str().ok_or("no model")?, numbers)?;
    }
    Ok(found)
}

// ── Antigravity ──

/// What a folder's databases are to a conversation.
#[derive(Default)]
struct AgyFamily {
    own: Vec<(String, PathBuf)>,
    /// Could not be read, so may be a Subagent's.
    unknown: Vec<(String, PathBuf)>,
}

/// One database per conversation, a Subagent's too, which names the pane's
/// own conversation in its metadata. `gen_metadata` has a row per model call
/// and no times, so a Turn is the rows added since its start.
fn agy_family(home: &HostHome, session: &SessionRef) -> Result<AgyFamily, Unknown> {
    let root = safe_id(&session.id)?;
    let dir = home.home.join(".gemini/antigravity-cli/conversations");
    let mut family = AgyFamily::default();
    for path in entries(&dir) {
        let Some(id) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".db")) else { continue };
        let names_root = || -> Result<bool, Unknown> {
            let conn = open(&path)?;
            let mut rows = conn.prepare("SELECT data FROM trajectory_metadata_blob").map_err(sql)?;
            let mut rows = rows.query([]).map_err(sql)?;
            while let Some(row) = rows.next().map_err(sql)? {
                let data: Vec<u8> = row.get(0).map_err(sql)?;
                if data.windows(root.len()).any(|w| w == root.as_bytes()) {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        match if id == root { Ok(true) } else { names_root() } {
            Ok(true) => family.own.push((id.to_string(), path.clone())),
            Ok(false) => {}
            Err(_) => family.unknown.push((id.to_string(), path.clone())),
        }
    }
    Ok(family)
}

/// Whether a database was written to at `since` or later, or that cannot be
/// told.
fn written_since(path: &Path, since: i64) -> bool {
    let wal = path.with_extension("db-wal");
    [path, &wal].iter().filter(|p| p.exists()).any(|p| {
        let at = std::fs::metadata(p).and_then(|m| m.modified()).ok();
        at.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            // File times can be coarse.
            .is_none_or(|t| i64::try_from(t.as_millis()).unwrap_or(i64::MAX) >= since - 2_000)
    })
}

/// How many model calls each conversation of the family has had; `null` for
/// one that could not be read.
pub fn agy_mark(home: &HostHome, session: &SessionRef) -> Result<Value, Unknown> {
    let mut counts = BTreeMap::new();
    let family = agy_family(home, session)?;
    for (id, path) in family.own {
        let next: i64 = open(&path)?
            .query_row("SELECT COALESCE(MAX(idx) + 1, 0) FROM gen_metadata", [], |r| r.get(0))
            .map_err(sql)?;
        counts.insert(id, Some(next));
    }
    counts.extend(family.unknown.into_iter().map(|(id, _)| (id, None)));
    Ok(json!(counts))
}

pub fn agy(
    home: &HostHome,
    session: &SessionRef,
    since: i64,
    mark: Option<&Value>,
    until: Option<&Value>,
) -> Result<Found, Unknown> {
    let mark = mark.and_then(Value::as_object).ok_or("the Turn's start was not marked")?;
    // One that was not there began later.
    let marked = |mark: &serde_json::Map<String, Value>, id: &str| match mark.get(id) {
        None => Ok(0),
        Some(n) => n.as_i64().ok_or("a conversation could not be read when it was marked"),
    };
    let mut found = Found::default();
    let family = agy_family(home, session)?;
    if !family.own.iter().any(|(id, _)| *id == session.id) {
        return Err("the conversation is not there".into());
    }
    // An old or damaged one that nothing was added to has no part in this.
    if family.unknown.iter().any(|(_, path)| written_since(path, since)) {
        return Err("a conversation of this Turn's time cannot be read".into());
    }
    for (id, path) in family.own {
        let from = marked(mark, &id)?;
        let to = until.and_then(Value::as_object).map(|u| marked(u, &id)).transpose()?;
        let conn = open(&path)?;
        let mut rows = conn.prepare("SELECT idx, data FROM gen_metadata ORDER BY idx").map_err(sql)?;
        let rows = rows
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))
            .map_err(sql)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql)?;
        // Rewound: its numbers are used a second time.
        if rows.last().map_or(0, |(idx, _)| idx + 1) < from.max(to.unwrap_or(0)) {
            return Err("the conversation went back".into());
        }
        for (_, data) in rows.iter().filter(|(idx, _)| *idx >= from && to.is_none_or(|to| *idx < to)) {
            let (model, numbers) = agy_call(data).ok_or("an unreadable model call")?;
            found.add(&model, numbers)?;
        }
    }
    Ok(found)
}

/// One model call, from a protobuf message with no public description. The
/// usage holds the output in total and in its two parts; that they agree is
/// what tells the fields still mean this.
fn agy_call(data: &[u8]) -> Option<(String, [i64; 4])> {
    let call = proto_fields(data)?.into_iter().find_map(|(n, f)| f.bytes().filter(|_| n == 1))?;
    let call = proto_fields(call)?;
    let usage = call.iter().find_map(|(n, f)| f.bytes().filter(|_| *n == 4))?;
    let usage = proto_fields(usage)?;
    // Zero is written as a missing field.
    let number = |field| match usage.iter().find(|(n, _)| *n == field) {
        Some((_, Field::Number(v))) => i64::try_from(*v).ok(),
        Some(_) => None,
        None => Some(0),
    };
    let model = call.iter().find_map(|(n, f)| f.bytes().filter(|_| *n == 19))?;
    let output = number(3)?;
    if output != number(9)?.checked_add(number(10)?)? {
        return None;
    }
    let model = String::from_utf8(model.to_vec()).ok()?;
    Some((model, [number(2)?, number(4)?, number(5)?, output]))
}

enum Field<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

impl<'a> Field<'a> {
    fn bytes(&self) -> Option<&'a [u8]> {
        match self {
            Field::Bytes(b) => Some(b),
            Field::Number(_) => None,
        }
    }
}

/// The fields of one protobuf message, by number.
fn proto_fields(mut data: &[u8]) -> Option<Vec<(u64, Field<'_>)>> {
    fn varint(data: &mut &[u8]) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let (byte, rest) = data.split_first()?;
            *data = rest;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }
    fn take<'a>(data: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        let (head, rest) = (data.get(..n)?, data.get(n..)?);
        *data = rest;
        Some(head)
    }
    let mut fields = Vec::new();
    while !data.is_empty() {
        let key = varint(&mut data)?;
        let field = match key & 7 {
            0 => Field::Number(varint(&mut data)?),
            1 => Field::Bytes(take(&mut data, 8)?),
            2 => {
                let n = usize::try_from(varint(&mut data)?).ok()?;
                Field::Bytes(take(&mut data, n)?)
            }
            5 => Field::Bytes(take(&mut data, 4)?),
            _ => return None,
        };
        fields.push((key >> 3, field));
    }
    Some(fields)
}
