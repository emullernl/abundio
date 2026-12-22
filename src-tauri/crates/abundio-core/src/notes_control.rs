//! `abundio notes read|append|write|edit` on the Host (ADR-0100). The note
//! in the database is the truth: a change is saved from the revision it was
//! made on, and every Client showing the Profile hears it, with what the
//! Agent did, so one with unsaved typing makes the same change in its editor
//! and saves again instead of losing either.

use serde_json::{json, Value};

use crate::control_host::HostLive;
use crate::control_local::{load_scope, CtlError};
use crate::control_protocol::{Caller, Request};
use crate::control_spawn::{err, tell};
use crate::host_api::Host;
use crate::notes_text as text;
use crate::workspace_store::NoteSave;

pub fn run(host: &Host<'_>, caller: &Caller, workspace_id: &str, request: &Request) -> Result<Value, CtlError> {
    let store = host.workspaces;
    match request {
        Request::NotesRead => Ok(json!({ "notes": text::to_text(&text::parse(&store.note(workspace_id)?.content)) })),
        Request::NotesAppend { text: added } => {
            let by = load_scope(&HostLive { host }, caller, workspace_id)?.caller_name;
            let change = json!({ "op": "append", "text": added, "byline": by });
            save(host, workspace_id, change, |doc| Ok(text::append(doc, added, &by)))?;
            Ok(json!({ "appended": true }))
        }
        Request::NotesWrite { text: whole } => {
            save(host, workspace_id, json!({ "op": "write", "text": whole }), |_| Ok(text::write(whole)))?;
            Ok(json!({ "written": true }))
        }
        Request::NotesEdit { old, new } => {
            save(host, workspace_id, json!({ "op": "edit", "old": old, "new": new }), |doc| {
                text::edit(doc, old, new).map_err(|e| match e {
                    text::EditRefusal::NotFound => {
                        err("not_found", "that text is not in the notes; copy it exactly from `abundio notes read`")
                    }
                    text::EditRefusal::Ambiguous => {
                        err("ambiguous", "that text appears more than once in the notes; quote more of it")
                    }
                })
            })?;
            Ok(json!({ "edited": true }))
        }
        _ => Err(err("internal", "not a notes call")),
    }
}

/// Change the note, on what it says now: a save that came in between is
/// read again and changed too, never overwritten.
fn save(
    host: &Host<'_>,
    workspace_id: &str,
    change: Value,
    f: impl Fn(&Value) -> Result<Value, CtlError>,
) -> Result<(), CtlError> {
    for _ in 0..20 {
        let note = host.workspaces.note(workspace_id)?;
        let content = f(&text::parse(&note.content))?.to_string();
        let NoteSave::Saved { revision } = host.workspaces.save_note(workspace_id, &content, Some(note.revision))? else {
            continue;
        };
        if let Some(profile) = host.workspaces.profile_of(workspace_id)? {
            let payload = json!({
                "workspaceId": workspace_id, "content": content, "revision": revision,
                "baseRevision": note.revision, "change": change,
            });
            tell(host, &profile, "note-changed", &payload);
        }
        return Ok(());
    }
    Err(err("internal", "the notes keep changing; try again in a moment"))
}
