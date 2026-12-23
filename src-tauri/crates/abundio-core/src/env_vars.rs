//! Per-Workspace environment variables, grouped into named Bundles.
//!
//! A Workspace owns one or more **Bundles**. Exactly one is *injected* — its
//! variables go into every PTY's environment at spawn. The rest are *on-demand*
//! and never enter any process environment; they are read only through the
//! `abundio-env` helper (see `hook_server.rs`).
//!
//! A linked git worktree inherits its main worktree's Bundles **by name**, and
//! an own variable of the same name overrides the inherited one. The caller
//! supplies the main-worktree Workspace id — worktree grouping is derived in
//! the frontend (`src/lib/worktreeGrouping.ts`) and is not recomputed here.
//!
//! ## Plaintext boundary
//!
//! Only [`EnvVarStore::reveal`] and the resolve methods produce plaintext.
//! [`EnvVarStore::list`] returns names and byte lengths so the settings UI can
//! render without ever holding a secret — plus [`prefix_of`], a deliberately
//! short leading fragment that the collapsed row shows instead of dots
//! (ADR-0048). Keep the full value out of the frontend: the JS heap is a much
//! larger attack surface than this process.
//!
//! ## Empty values
//!
//! A value may be the empty string, and that is a real state, not an absent
//! variable: `NAME=""` is exported to a spawned shell, so a program can tell
//! "set to nothing" from "not set". [`env_crypto::validate_value`] only bounds
//! the size, so nothing in Rust refuses one — the add form was the only gate.
//!
//! ## Export
//!
//! [`EnvVarStore::export_bundle`] is the second way plaintext leaves this
//! module: it renders a Bundle as `.env` text for the in-app **Export**.
//! [`env_export_to_path`] resolves *and* writes in one step, so a Bundle's
//! values never cross IPC — the frontend supplies only a path. To save on the
//! user's computer a Bundle that lives on a Host, `env_export_text` hands the
//! text to the desktop's Rust side, which writes the file there.

use std::collections::HashSet;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::env_crypto::{self, MasterKey};
use crate::error::AbundioError;


/// Name of the Bundle created automatically for a Workspace's first variable.
pub const DEFAULT_BUNDLE: &str = "default";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleMeta {
    pub id: String,
    /// The Workspace that owns this Bundle. For an inherited Bundle this is the
    /// main worktree, not the Workspace that was queried.
    pub workspace_id: String,
    pub name: String,
    pub injected: bool,
    pub position: i32,
    pub var_count: i32,
    /// True when this Bundle exists only on the main worktree.
    pub inherited: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvVarMeta {
    pub id: String,
    pub bundle_id: String,
    pub name: String,
    /// Plaintext byte length, derived as `ciphertext.len() - TAG_LEN`. Never a
    /// decryption.
    pub byte_len: i64,
    pub position: i32,
    /// True when this value comes from the main worktree rather than the
    /// queried Workspace.
    pub inherited: bool,
    /// True when the value could not be opened under the current master key —
    /// e.g. the database was restored onto a machine without the key. The row
    /// renders locked: visible and deletable, but not expandable.
    pub undecryptable: bool,
    /// The first [`PREFIX_CHARS`] characters of the value, for the collapsed
    /// row — `None` when there is no master key, the row will not open, the
    /// value is too short to have a safe prefix, or it does not start with four
    /// printable non-space characters. See [`prefix_of`] and ADR-0048.
    pub prefix: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvListResult {
    pub bundles: Vec<BundleMeta>,
    /// The Bundle the `vars` belong to, after defaulting.
    pub selected_bundle: String,
    pub vars: Vec<EnvVarMeta>,
    /// `None` when the master key is available. `Some(reason)` when the
    /// credential store is missing, locked or denied — the UI shows a banner
    /// with Retry and every row renders locked.
    pub key_error: Option<String>,
    /// Resolved size of the injected Bundle, and the platform budget. Lets the
    /// add form disable itself before a write would be rejected.
    pub bytes_used: i64,
    pub bytes_budget: i64,
}

/// What a terminal spawned right now would receive. Names and counts only.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InjectedSummary {
    pub bundle: String,
    /// Variables the Bundle resolves to, inherited ones included.
    pub var_count: i32,
    /// True when the Bundle comes from the main worktree.
    pub inherited: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvVarInput {
    pub name: String,
    pub value: String,
}

/// Owns its own SQLite connection.
///
/// Deliberately separate from `WorkspaceStore`: resolving a Workspace's
/// environment happens on the PTY spawn hot path, and must not queue behind the
/// workspace mutex while a git or telemetry write holds it. WAL mode makes
/// concurrent readers safe.
pub struct EnvVarStore {
    pub conn: Mutex<Connection>,
}

/// One bundle row, used internally before it becomes a `BundleMeta`.
struct BundleRow {
    id: String,
    workspace_id: String,
    name: String,
    injected: bool,
    position: i32,
}

impl EnvVarStore {
    pub fn new(conn: Connection) -> Self {
        Self {
            conn: Mutex::new(conn),
        }
    }

    // ── Reads ──

    /// Bundles and the variables of one Bundle. Never returns plaintext.
    ///
    /// `key` is passed in rather than fetched here so this method stays
    /// testable without a credential store. `None` means the key is
    /// unavailable: names still render and every value reports as locked. The
    /// caller fills in `key_error` with the reason.
    pub fn list(
        &self,
        workspace_id: &str,
        inherit_from: Option<&str>,
        bundle: Option<&str>,
        key: Option<&MasterKey>,
    ) -> Result<EnvListResult, AbundioError> {
        let conn = self.conn.lock().unwrap();

        let bundles = merged_bundles(&conn, workspace_id, inherit_from)?;

        // Pick the requested Bundle, else the injected one, else the first.
        let selected = bundle
            .filter(|b| bundles.iter().any(|x| x.name == *b))
            .map(|b| b.to_string())
            .or_else(|| bundles.iter().find(|b| b.injected).map(|b| b.name.clone()))
            .or_else(|| bundles.first().map(|b| b.name.clone()))
            .unwrap_or_else(|| DEFAULT_BUNDLE.to_string());

        let vars = merged_vars(&conn, workspace_id, inherit_from, &selected, key)?;

        // Budget is measured against the injected Bundle as it will actually be
        // resolved at spawn, inheritance included — that is what lands in the
        // environment block.
        // With injection off nothing lands in any environment block, so the
        // budget is zero — not `default`'s size, which would raise an
        // over-budget banner about a Bundle that is neither selected nor
        // injected.
        let injected_vars = match bundles.iter().find(|b| b.injected) {
            None => Vec::new(),
            Some(b) if b.name == selected => vars.clone(),
            Some(b) => merged_vars(&conn, workspace_id, inherit_from, &b.name, key)?,
        };
        // Must match what `build_env_injection` will actually consume, or the
        // add form would accept a variable the spawn path then drops.
        let bytes_used: i64 = injected_vars
            .iter()
            .map(|v| {
                env_crypto::injection_cost(v.name.len(), v.byte_len.max(0) as usize) as i64
            })
            .sum();

        Ok(EnvListResult {
            bundles,
            selected_bundle: selected,
            vars,
            key_error: None,
            bytes_used,
            bytes_budget: env_crypto::MAX_INJECTED_BYTES as i64,
        })
    }

    /// Plaintext for a single variable. The only path that hands a secret to
    /// the frontend, and only on an explicit user expand.
    pub fn reveal(
        &self,
        key: &MasterKey,
        workspace_id: &str,
        inherit_from: Option<&str>,
        bundle: &str,
        name: &str,
    ) -> Result<String, AbundioError> {
        let conn = self.conn.lock().unwrap();

        // Own value wins; fall back to the inherited Bundle of the same name.
        let mut sources = vec![workspace_id];
        if let Some(parent) = inherit_from {
            sources.push(parent);
        }
        for source in sources {
            if let Some((nonce, ciphertext)) = lookup_var(&conn, source, bundle, name)? {
                let plain = env_crypto::open(key, name, &nonce, &ciphertext)?;
                return String::from_utf8(plain.to_vec())
                    .map_err(|_| AbundioError::Crypto("value is not valid UTF-8".to_string()));
            }
        }
        Err(AbundioError::NotFound(format!(
            "environment variable {name}"
        )))
    }

    /// Render one Bundle as `.env` text for the in-app Export — own rows only.
    ///
    /// Unlike [`EnvVarStore::resolve_bundle`] this does *not* fall back to
    /// inherited rows, and it is not lenient about a row that will not open: a
    /// file that silently omits a secret is worse than no file, because the
    /// user finds out when `source`ing it, not here. Every unreadable row is
    /// named in the error.
    pub fn export_bundle(
        &self,
        key: &MasterKey,
        workspace_id: &str,
        bundle: &str,
        workspace_name: &str,
        now: i64,
    ) -> Result<String, AbundioError> {
        let conn = self.conn.lock().unwrap();

        let Some(row) = find_bundle(&conn, workspace_id, bundle)? else {
            return Err(AbundioError::NotFound(format!("bundle {bundle}")));
        };

        let mut stmt = conn.prepare(
            "SELECT name, nonce, ciphertext FROM workspace_env_vars
             WHERE bundle_id = ?1 ORDER BY position ASC, name ASC",
        )?;
        let rows = stmt
            .query_map(params![row.id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut pairs: Vec<(String, Zeroizing<String>)> = Vec::with_capacity(rows.len());
        let mut failed: Vec<String> = Vec::new();
        for (name, nonce, ciphertext) in rows {
            match env_crypto::open(key, &name, &nonce, &ciphertext) {
                Ok(plain) => match String::from_utf8(plain.to_vec()) {
                    Ok(text) => pairs.push((name, Zeroizing::new(text))),
                    Err(_) => failed.push(name),
                },
                Err(_) => failed.push(name),
            }
        }
        if !failed.is_empty() {
            return Err(AbundioError::InvalidOperation(format!(
                "Cannot export {bundle}: {n} variable(s) could not be decrypted ({names}). Nothing was written.",
                n = failed.len(),
                names = failed.join(", ")
            )));
        }

        Ok(render_dotenv(workspace_name, bundle, &pairs, now))
    }

    /// Whether this Workspace's injected Bundle holds anything at all.
    ///
    /// Deliberately requires no master key: it runs on every PTY spawn, and
    /// asking the OS credential store there would pop a Keychain prompt at the
    /// first terminal for users who never touch this feature — and would create
    /// a key they never asked for.
    pub fn has_injected_vars(
        &self,
        workspace_id: &str,
        inherit_from: Option<&str>,
    ) -> Result<bool, AbundioError> {
        let conn = self.conn.lock().unwrap();
        let bundles = merged_bundles(&conn, workspace_id, inherit_from)?;
        let Some(injected) = bundles.iter().find(|b| b.injected) else {
            return Ok(false);
        };
        let mut sources = vec![workspace_id];
        if let Some(parent) = inherit_from {
            sources.push(parent);
        }
        for source in sources {
            if let Some(row) = find_bundle(&conn, source, &injected.name)? {
                if var_count(&conn, &row.id)? > 0 {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// The injected Bundle, fully resolved, for PTY spawn.
    ///
    /// Rows that fail to open are skipped with a log line rather than returning
    /// an error: a credential problem must never prevent a terminal opening.
    pub fn resolve_for_spawn(
        &self,
        key: &MasterKey,
        workspace_id: &str,
        inherit_from: Option<&str>,
    ) -> Result<Vec<(String, Zeroizing<String>)>, AbundioError> {
        let conn = self.conn.lock().unwrap();
        let bundles = merged_bundles(&conn, workspace_id, inherit_from)?;
        let Some(injected) = bundles.iter().find(|b| b.injected) else {
            return Ok(Vec::new());
        };
        resolve_pairs(&conn, key, workspace_id, inherit_from, &injected.name)
    }

    /// A named Bundle, fully resolved. Backs `abundio-env print <bundle>`.
    pub fn resolve_bundle(
        &self,
        key: &MasterKey,
        workspace_id: &str,
        inherit_from: Option<&str>,
        bundle: &str,
    ) -> Result<Vec<(String, Zeroizing<String>)>, AbundioError> {
        let conn = self.conn.lock().unwrap();
        let bundles = merged_bundles(&conn, workspace_id, inherit_from)?;
        if !bundles.iter().any(|b| b.name == bundle) {
            return Err(AbundioError::NotFound(format!("bundle {bundle}")));
        }
        resolve_pairs(&conn, key, workspace_id, inherit_from, bundle)
    }

    /// Bundle names visible to a Workspace. Backs `abundio-env list`.
    pub fn bundle_names(
        &self,
        workspace_id: &str,
        inherit_from: Option<&str>,
    ) -> Result<Vec<String>, AbundioError> {
        let conn = self.conn.lock().unwrap();
        Ok(merged_bundles(&conn, workspace_id, inherit_from)?
            .into_iter()
            .map(|b| b.name)
            .collect())
    }

    // ── Bundle mutations ──

    pub fn create_bundle(
        &self,
        workspace_id: &str,
        inherit_from: Option<&str>,
        name: &str,
    ) -> Result<BundleMeta, AbundioError> {
        env_crypto::validate_bundle_name(name)?;
        let name = name.trim();
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        if find_bundle(&tx, workspace_id, name)?.is_some() {
            return Err(AbundioError::InvalidOperation(format!(
                "A bundle named '{name}' already exists"
            )));
        }
        let row = create_own_bundle(&tx, workspace_id, inherit_from, name)?;
        tx.commit()?;
        Ok(to_meta(row, 0, false))
    }

    pub fn rename_bundle(
        &self,
        workspace_id: &str,
        from: &str,
        to: &str,
    ) -> Result<(), AbundioError> {
        env_crypto::validate_bundle_name(to)?;
        let to = to.trim();
        let conn = self.conn.lock().unwrap();
        let Some(row) = find_bundle(&conn, workspace_id, from)? else {
            return Err(AbundioError::NotFound(format!("bundle {from}")));
        };
        if from != to && find_bundle(&conn, workspace_id, to)?.is_some() {
            return Err(AbundioError::InvalidOperation(format!(
                "A bundle named '{to}' already exists"
            )));
        }
        conn.execute(
            "UPDATE workspace_env_bundles SET name = ?1, updated_at = unixepoch() WHERE id = ?2",
            params![to, row.id],
        )?;
        Ok(())
    }

    /// Mark a Bundle injected, clearing the flag on its siblings in the same
    /// transaction. The partial unique index would reject the write otherwise.
    ///
    /// Creates the row for a Bundle the Workspace can *see* but does not own —
    /// an inherited one, or the placeholder `default` shown before the first
    /// variable exists. Injecting what is on screen must work, and the Bundle's
    /// variables still resolve through inheritance.
    ///
    /// A name visible nowhere stays a `NotFound`. Materialising those too would
    /// turn a stale UI (a Bundle deleted or renamed in another window) into
    /// "created an empty bundle and injected it" — the Workspace would switch to
    /// an empty environment with nothing on screen saying so.
    pub fn set_injected(
        &self,
        workspace_id: &str,
        inherit_from: Option<&str>,
        name: &str,
    ) -> Result<(), AbundioError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let row = match find_bundle(&tx, workspace_id, name)? {
            Some(row) => row,
            None if merged_bundles(&tx, workspace_id, inherit_from)?
                .iter()
                .any(|b| b.name == name) =>
            {
                create_own_bundle(&tx, workspace_id, inherit_from, name)?
            }
            None => return Err(AbundioError::NotFound(format!("bundle {name}"))),
        };
        tx.execute(
            "UPDATE workspace_env_bundles SET injected = 0, updated_at = unixepoch()
             WHERE workspace_id = ?1",
            params![workspace_id],
        )?;
        tx.execute(
            "UPDATE workspace_env_bundles SET injected = 1, updated_at = unixepoch() WHERE id = ?1",
            params![row.id],
        )?;
        // Choosing a Bundle is how a Workspace comes back out of "injection off".
        set_injection_disabled(&tx, workspace_id, false)?;
        tx.commit()?;
        Ok(())
    }

    /// Turn injection off entirely: no Bundle is injected, so new terminals in
    /// this Workspace start with a plain environment. Every Bundle stays put and
    /// remains readable on demand via `abundio-env`.
    ///
    /// "Off" is a **stored flag**, not the absence of an `injected` row. It has
    /// to be: a linked worktree inherits its main worktree's Bundles, so an
    /// opt-out expressed only as "none of my own rows is injected" would be
    /// undone the moment the parent injected a different Bundle. The flag is
    /// checked before inheritance and cleared by `set_injected`.
    ///
    /// The own rows are cleared too, so the two representations never disagree.
    pub fn clear_injected(&self, workspace_id: &str) -> Result<(), AbundioError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE workspace_env_bundles SET injected = 0, updated_at = unixepoch()
             WHERE workspace_id = ?1",
            params![workspace_id],
        )?;
        set_injection_disabled(&tx, workspace_id, true)?;
        tx.commit()?;
        Ok(())
    }

    /// Which Bundle a terminal spawned right now would receive, and how many
    /// variables it resolves to. `None` when injection is off.
    ///
    /// Needs no master key — it counts rows, never opens them — so the status
    /// pill can ask for it on every Workspace switch without touching the OS
    /// credential store.
    pub fn injected_summary(
        &self,
        workspace_id: &str,
        inherit_from: Option<&str>,
    ) -> Result<Option<InjectedSummary>, AbundioError> {
        let conn = self.conn.lock().unwrap();
        let bundles = merged_bundles(&conn, workspace_id, inherit_from)?;
        let Some(injected) = bundles.iter().find(|b| b.injected) else {
            return Ok(None);
        };
        let vars = merged_vars(&conn, workspace_id, inherit_from, &injected.name, None)?;
        Ok(Some(InjectedSummary {
            bundle: injected.name.clone(),
            var_count: vars.len() as i32,
            inherited: injected.inherited,
        }))
    }

    /// Delete a Bundle and its variables. The last Bundle cannot be deleted;
    /// deleting the injected one promotes the next by position.
    pub fn delete_bundle(&self, workspace_id: &str, name: &str) -> Result<(), AbundioError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let Some(row) = find_bundle(&tx, workspace_id, name)? else {
            return Err(AbundioError::NotFound(format!("bundle {name}")));
        };
        let total: i64 = tx.query_row(
            "SELECT COUNT(*) FROM workspace_env_bundles WHERE workspace_id = ?1",
            params![workspace_id],
            |r| r.get(0),
        )?;
        if total <= 1 {
            return Err(AbundioError::InvalidOperation(
                "A workspace must keep at least one bundle".into(),
            ));
        }
        let was_injected = row.injected;
        tx.execute(
            "DELETE FROM workspace_env_bundles WHERE id = ?1",
            params![row.id],
        )?;
        if was_injected {
            // Promote the next Bundle so the Workspace always has exactly one
            // injected Bundle — the spawn path relies on finding it.
            if let Some(next) = tx
                .query_row(
                    "SELECT id FROM workspace_env_bundles WHERE workspace_id = ?1
                     ORDER BY position ASC, name ASC LIMIT 1",
                    params![workspace_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                tx.execute(
                    "UPDATE workspace_env_bundles SET injected = 1 WHERE id = ?1",
                    params![next],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // ── Variable mutations ──

    /// Insert or replace one variable. Creates the Bundle on the queried
    /// Workspace if it exists only on the main worktree — that is how editing
    /// an inherited value becomes an override.
    pub fn upsert(
        &self,
        key: &MasterKey,
        workspace_id: &str,
        inherit_from: Option<&str>,
        bundle: &str,
        name: &str,
        value: &str,
    ) -> Result<EnvVarMeta, AbundioError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let meta = upsert_one(&tx, key, workspace_id, inherit_from, bundle, name, value)?;
        tx.commit()?;
        Ok(meta)
    }

    /// Bulk import. All-or-nothing: one invalid name aborts the whole paste, so
    /// a `.env` import can never land half-applied.
    pub fn upsert_many(
        &self,
        key: &MasterKey,
        workspace_id: &str,
        inherit_from: Option<&str>,
        bundle: &str,
        entries: &[EnvVarInput],
    ) -> Result<Vec<EnvVarMeta>, AbundioError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            out.push(upsert_one(
                &tx,
                key,
                workspace_id,
                inherit_from,
                bundle,
                &entry.name,
                &entry.value,
            )?);
        }
        tx.commit()?;
        Ok(out)
    }

    pub fn delete(&self, workspace_id: &str, bundle: &str, name: &str) -> Result<(), AbundioError> {
        let conn = self.conn.lock().unwrap();
        let Some(row) = find_bundle(&conn, workspace_id, bundle)? else {
            return Err(AbundioError::NotFound(format!("bundle {bundle}")));
        };
        conn.execute(
            "DELETE FROM workspace_env_vars WHERE bundle_id = ?1 AND name = ?2",
            params![row.id, name],
        )?;
        Ok(())
    }

    pub fn reorder(
        &self,
        workspace_id: &str,
        bundle: &str,
        names: &[String],
    ) -> Result<(), AbundioError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let Some(row) = find_bundle(&tx, workspace_id, bundle)? else {
            return Err(AbundioError::NotFound(format!("bundle {bundle}")));
        };
        for (i, name) in names.iter().enumerate() {
            tx.execute(
                "UPDATE workspace_env_vars SET position = ?1 WHERE bundle_id = ?2 AND name = ?3",
                params![i as i32, row.id, name],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

// ── Free helpers (take a &Connection so they work inside a transaction too) ──

/// Create the Workspace's own copy of `bundle`, deciding the injected flag from
/// context.
///
/// This is subtle and was previously wrong. A Workspace's first bundle should
/// normally become the injected one — but a linked worktree that *inherits* an
/// injected bundle already has an environment, and marking a freshly-created
/// local bundle injected would shadow it and leave the worktree with nothing.
/// So: when overriding an inherited bundle, mirror the parent's flag; otherwise
/// only claim injected if nothing else already provides one.
fn create_own_bundle(
    conn: &Connection,
    workspace_id: &str,
    inherit_from: Option<&str>,
    bundle: &str,
) -> Result<BundleRow, AbundioError> {
    env_crypto::validate_bundle_name(bundle)?;

    let inherited_same_name =
        inherit_from.and_then(|parent| find_bundle(conn, parent, bundle).ok().flatten());

    let injected = match inherited_same_name {
        // Overriding an inherited bundle: keep whatever role it already had.
        Some(parent_row) => parent_row.injected,
        None => {
            let own: i64 = conn.query_row(
                "SELECT COUNT(*) FROM workspace_env_bundles WHERE workspace_id = ?1",
                params![workspace_id],
                |r| r.get(0),
            )?;
            let inherits_injected = match inherit_from {
                Some(parent) => bundles_of(conn, parent)?.iter().any(|b| b.injected),
                None => false,
            };
            // A Workspace that opted out stays opted out: its first Bundle must
            // not quietly re-enable injection.
            own == 0 && !inherits_injected && !injection_disabled(conn, workspace_id)?
        }
    };

    // At most one injected bundle per Workspace — the partial unique index
    // would otherwise reject this insert.
    if injected {
        conn.execute(
            "UPDATE workspace_env_bundles SET injected = 0 WHERE workspace_id = ?1",
            params![workspace_id],
        )?;
    }
    insert_bundle(conn, workspace_id, bundle, injected)
}

fn insert_bundle(
    conn: &Connection,
    workspace_id: &str,
    name: &str,
    injected: bool,
) -> Result<BundleRow, AbundioError> {
    let position: i32 = conn
        .query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM workspace_env_bundles
             WHERE workspace_id = ?1",
            params![workspace_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let id = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO workspace_env_bundles (id, workspace_id, name, injected, position)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, workspace_id, name, injected as i32, position],
    )?;
    Ok(BundleRow {
        id,
        workspace_id: workspace_id.to_string(),
        name: name.to_string(),
        injected,
        position,
    })
}

fn find_bundle(
    conn: &Connection,
    workspace_id: &str,
    name: &str,
) -> Result<Option<BundleRow>, AbundioError> {
    Ok(conn
        .query_row(
            "SELECT id, workspace_id, name, injected, position FROM workspace_env_bundles
             WHERE workspace_id = ?1 AND name = ?2",
            params![workspace_id, name],
            |r| {
                Ok(BundleRow {
                    id: r.get(0)?,
                    workspace_id: r.get(1)?,
                    name: r.get(2)?,
                    injected: r.get::<_, i32>(3)? != 0,
                    position: r.get(4)?,
                })
            },
        )
        .optional()?)
}

fn bundles_of(conn: &Connection, workspace_id: &str) -> Result<Vec<BundleRow>, AbundioError> {
    let mut stmt = conn.prepare(
        "SELECT id, workspace_id, name, injected, position FROM workspace_env_bundles
         WHERE workspace_id = ?1 ORDER BY position ASC, name ASC",
    )?;
    let rows = stmt
        .query_map(params![workspace_id], |r| {
            Ok(BundleRow {
                id: r.get(0)?,
                workspace_id: r.get(1)?,
                name: r.get(2)?,
                injected: r.get::<_, i32>(3)? != 0,
                position: r.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Whether this Workspace has opted out of injection entirely. A Workspace row
/// that has gone missing reads as "not disabled" — the caller then finds no
/// Bundles either, so the answer is the same.
fn injection_disabled(conn: &Connection, workspace_id: &str) -> Result<bool, AbundioError> {
    Ok(conn
        .query_row(
            "SELECT env_injection_disabled FROM workspaces WHERE id = ?1",
            params![workspace_id],
            |r| r.get::<_, i32>(0),
        )
        .optional()?
        .unwrap_or(0)
        != 0)
}

fn set_injection_disabled(
    conn: &Connection,
    workspace_id: &str,
    disabled: bool,
) -> Result<(), AbundioError> {
    conn.execute(
        "UPDATE workspaces SET env_injection_disabled = ?2 WHERE id = ?1",
        params![workspace_id, disabled as i32],
    )?;
    Ok(())
}

fn var_count(conn: &Connection, bundle_id: &str) -> Result<i32, AbundioError> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM workspace_env_vars WHERE bundle_id = ?1",
        params![bundle_id],
        |r| r.get(0),
    )?)
}

fn to_meta(row: BundleRow, var_count: i32, inherited: bool) -> BundleMeta {
    BundleMeta {
        id: row.id,
        workspace_id: row.workspace_id,
        name: row.name,
        injected: row.injected,
        position: row.position,
        var_count,
        inherited,
    }
}

/// Own Bundles, plus any main-worktree Bundle whose name the Workspace does not
/// already have. Own entries win, which is what makes an override work.
fn merged_bundles(
    conn: &Connection,
    workspace_id: &str,
    inherit_from: Option<&str>,
) -> Result<Vec<BundleMeta>, AbundioError> {
    let own = bundles_of(conn, workspace_id)?;
    let own_names: HashSet<String> = own.iter().map(|b| b.name.clone()).collect();

    let mut out: Vec<BundleMeta> = Vec::new();
    for row in own {
        let count = var_count(conn, &row.id)?;
        out.push(to_meta(row, count, false));
    }

    if let Some(parent) = inherit_from {
        for row in bundles_of(conn, parent)? {
            if own_names.contains(&row.name) {
                continue;
            }
            let count = var_count(conn, &row.id)?;
            out.push(to_meta(row, count, true));
        }
    }

    // A Workspace with no Bundles at all still shows `default`, so the add form
    // has somewhere to write. It is materialised lazily on the first upsert.
    if out.is_empty() {
        out.push(BundleMeta {
            id: String::new(),
            workspace_id: workspace_id.to_string(),
            name: DEFAULT_BUNDLE.to_string(),
            injected: true,
            position: 0,
            var_count: 0,
            inherited: false,
        });
    }

    // At most one Bundle may read as injected — and zero is a legitimate state.
    // The opt-out is checked BEFORE inheritance on purpose: a worktree that
    // turned injection off must stay off even after its main worktree injects
    // some other Bundle. An own bundle wins over an inherited one carrying the
    // same flag — otherwise a Workspace that has overridden its parent's
    // injected bundle would show two bolts, and callers picking "the injected
    // one" by `find` would depend on ordering.
    let chosen = if injection_disabled(conn, workspace_id)? {
        None
    } else {
        out.iter()
            .position(|b| b.injected && !b.inherited)
            .or_else(|| out.iter().position(|b| b.injected))
    };
    for (i, b) in out.iter_mut().enumerate() {
        b.injected = Some(i) == chosen;
    }
    Ok(out)
}

/// Variables of one Bundle name: inherited first, then own (own wins by name).
fn merged_vars(
    conn: &Connection,
    workspace_id: &str,
    inherit_from: Option<&str>,
    bundle: &str,
    key: Option<&MasterKey>,
) -> Result<Vec<EnvVarMeta>, AbundioError> {
    let mut out: Vec<EnvVarMeta> = Vec::new();

    if let Some(parent) = inherit_from {
        for mut meta in vars_of(conn, parent, bundle, key)? {
            meta.inherited = true;
            out.push(meta);
        }
    }
    for meta in vars_of(conn, workspace_id, bundle, key)? {
        // An own variable replaces the inherited one of the same name.
        out.retain(|v| v.name != meta.name);
        out.push(meta);
    }
    Ok(out)
}

fn vars_of(
    conn: &Connection,
    workspace_id: &str,
    bundle: &str,
    key: Option<&MasterKey>,
) -> Result<Vec<EnvVarMeta>, AbundioError> {
    let Some(row) = find_bundle(conn, workspace_id, bundle)? else {
        return Ok(Vec::new());
    };
    let mut stmt = conn.prepare(
        "SELECT id, name, nonce, ciphertext, position, updated_at FROM workspace_env_vars
         WHERE bundle_id = ?1 ORDER BY position ASC, name ASC",
    )?;
    let rows = stmt
        .query_map(params![row.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, Vec<u8>>(3)?,
                r.get::<_, i32>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows
        .into_iter()
        .map(|(id, name, nonce, ciphertext, position, updated_at)| {
            // With a key available, probe each row so the UI can mark
            // unreadable values, and keep the short prefix the collapsed row
            // shows. The plaintext itself is dropped immediately.
            let (undecryptable, prefix) = match key {
                Some(k) => match env_crypto::open(k, &name, &nonce, &ciphertext) {
                    Ok(plain) => (false, prefix_of(&plain)),
                    Err(_) => (true, None),
                },
                None => (true, None),
            };
            EnvVarMeta {
                id,
                bundle_id: row.id.clone(),
                byte_len: env_crypto::plaintext_len(ciphertext.len()),
                name,
                position,
                inherited: false,
                undecryptable,
                prefix,
                updated_at,
            }
        })
        .collect())
}

fn lookup_var(
    conn: &Connection,
    workspace_id: &str,
    bundle: &str,
    name: &str,
) -> Result<Option<(Vec<u8>, Vec<u8>)>, AbundioError> {
    let Some(row) = find_bundle(conn, workspace_id, bundle)? else {
        return Ok(None);
    };
    Ok(conn
        .query_row(
            "SELECT nonce, ciphertext FROM workspace_env_vars WHERE bundle_id = ?1 AND name = ?2",
            params![row.id, name],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
        )
        .optional()?)
}

/// How many leading characters of a value the collapsed row shows.
///
/// Four is enough to tell `sk-live-…` from `sk-test-…` — the case this exists
/// for, catching a variable pasted into the wrong Bundle — and short enough
/// that the remainder is still the secret. See ADR-0048.
pub const PREFIX_CHARS: usize = 4;

/// The leading fragment of a value that the collapsed row may show.
///
/// Deliberately conservative, because this puts part of every secret on screen
/// without an explicit reveal:
///
///  - `None` for a value of [`PREFIX_CHARS`] characters or fewer. A short
///    secret has no safe prefix — showing four of five characters is showing it.
///  - `None` unless the first four characters are all printable and none is
///    whitespace. A value starting with a newline or a space would render as an
///    empty prefix, which reads as a broken row.
///  - Counted in Unicode scalar values, not bytes: slicing UTF-8 by bytes can
///    land mid-character and produce a replacement glyph.
pub fn prefix_of(plaintext: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(plaintext).ok()?;
    let mut chars = text.chars();
    let mut head = String::with_capacity(PREFIX_CHARS * 4);
    for _ in 0..PREFIX_CHARS {
        let c = chars.next()?;
        if c.is_whitespace() || c.is_control() {
            return None;
        }
        head.push(c);
    }
    // More than PREFIX_CHARS characters, or there is nothing left to hide.
    chars.next()?;
    Some(head)
}

/// Render one Bundle as `.env` text: a header comment, then one
/// `NAME="value"` line per variable, own rows only.
///
/// Own rows only on purpose: an inherited variable belongs to the main
/// worktree, and an export written in a linked worktree must not carry the
/// primary's secrets. That is the one deliberate difference from
/// `abundio-env print`, which resolves inheritance because a process needs the
/// effective environment.
///
/// Quoting is [`crate::hook_server::quote_dotenv_value`], the same function
/// `abundio-env print` uses, so both outputs round-trip through `parseDotenv`.
fn render_dotenv(
    workspace_name: &str,
    bundle: &str,
    vars: &[(String, Zeroizing<String>)],
    now: i64,
) -> String {
    let stamp = format_timestamp(now);
    // The header is a comment, so anything that could end the line early would
    // turn the rest of a Workspace name into a real `NAME=value` line.
    let workspace_name = workspace_name.replace(['\n', '\r'], " ");
    let bundle = bundle.replace(['\n', '\r'], " ");
    let mut out = String::with_capacity(
        64 + vars
            .iter()
            .map(|(n, v)| n.len() + v.len() + 4)
            .sum::<usize>(),
    );
    out.push_str(&format!(
        "# Abundio environment export — {workspace_name} / {bundle} — {stamp}\n"
    ));
    for (name, value) in vars {
        out.push_str(name);
        out.push('=');
        out.push_str(&crate::hook_server::quote_dotenv_value(value));
        out.push('\n');
    }
    out
}

/// `YYYY-MM-DDTHH:MM:SSZ`. The timestamp is informational: it is what makes a
/// stale export obvious once the file has been emailed around.
fn format_timestamp(unix_secs: i64) -> String {
    match chrono::DateTime::from_timestamp(unix_secs, 0) {
        Some(dt) => dt.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        None => "unknown".to_string(),
    }
}

/// Resolve one Bundle to plaintext pairs, inherited first then own.
///
/// A row that fails to open is skipped and logged, never propagated: this runs
/// on the spawn path and on the helper path, and neither may be broken by one
/// bad row.
fn resolve_pairs(
    conn: &Connection,
    key: &MasterKey,
    workspace_id: &str,
    inherit_from: Option<&str>,
    bundle: &str,
) -> Result<Vec<(String, Zeroizing<String>)>, AbundioError> {
    let mut out: Vec<(String, Zeroizing<String>)> = Vec::new();
    let mut sources: Vec<&str> = Vec::new();
    if let Some(parent) = inherit_from {
        sources.push(parent);
    }
    sources.push(workspace_id);

    for source in sources {
        let Some(row) = find_bundle(conn, source, bundle)? else {
            continue;
        };
        let mut stmt = conn.prepare(
            "SELECT name, nonce, ciphertext FROM workspace_env_vars
             WHERE bundle_id = ?1 ORDER BY position ASC, name ASC",
        )?;
        let rows = stmt
            .query_map(params![row.id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        for (name, nonce, ciphertext) in rows {
            match env_crypto::open(key, &name, &nonce, &ciphertext) {
                Ok(plain) => match String::from_utf8(plain.to_vec()) {
                    Ok(value) => {
                        out.retain(|(existing, _)| existing != &name);
                        out.push((name, Zeroizing::new(value)));
                    }
                    Err(_) => log::warn!("[env] {name} is not valid UTF-8, skipping"),
                },
                Err(_) => log::warn!("[env] {name} could not be decrypted, skipping"),
            }
        }
    }
    Ok(out)
}

fn upsert_one(
    conn: &Connection,
    key: &MasterKey,
    workspace_id: &str,
    inherit_from: Option<&str>,
    bundle: &str,
    name: &str,
    value: &str,
) -> Result<EnvVarMeta, AbundioError> {
    env_crypto::validate_name(name)?;
    env_crypto::validate_value(value)?;

    // The Bundle may exist only on the main worktree; materialise an own copy
    // so this write becomes an override rather than failing.
    let row = match find_bundle(conn, workspace_id, bundle)? {
        Some(row) => row,
        None => create_own_bundle(conn, workspace_id, inherit_from, bundle)?,
    };

    let (nonce, ciphertext) = env_crypto::seal(key, name, value.as_bytes())?;
    let position: i32 = conn
        .query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM workspace_env_vars WHERE bundle_id = ?1",
            params![row.id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let new_id = Uuid::new_v4().to_string();

    conn.execute(
        "INSERT INTO workspace_env_vars (id, bundle_id, name, nonce, ciphertext, position)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(bundle_id, name) DO UPDATE SET
             nonce = excluded.nonce,
             ciphertext = excluded.ciphertext,
             updated_at = unixepoch()",
        params![new_id, row.id, name, nonce, ciphertext, position],
    )?;

    let (id, position, updated_at) = conn.query_row(
        "SELECT id, position, updated_at FROM workspace_env_vars
         WHERE bundle_id = ?1 AND name = ?2",
        params![row.id, name],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i32>(1)?,
                r.get::<_, i64>(2)?,
            ))
        },
    )?;

    Ok(EnvVarMeta {
        id,
        bundle_id: row.id,
        name: name.to_string(),
        byte_len: value.len() as i64,
        position,
        inherited: false,
        undecryptable: false,
        prefix: prefix_of(value.as_bytes()),
        updated_at,
    })
}

/// Write the exported `.env` text, owner-only where the platform has modes.
///
/// The file holds every value in plaintext, and `std::fs::write` creates it
/// with the default umask (0644 on most systems), which leaves a Bundle of
/// credentials readable by every local user. The mode is set at creation, so
/// the plaintext is never momentarily world-readable.
///
/// Written to a temporary file in the same folder, then renamed into place: a
/// failed write leaves an existing file as it was and no partial one behind.
/// `std::fs::rename` replaces an existing file on Windows too, so nothing is
/// deleted first. The result is a new file: the owner, ACLs and hard links of
/// one it replaces are not kept.
pub fn write_secret_file(path: &str, bytes: &[u8]) -> Result<(), AbundioError> {
    use std::io::Write;
    use std::path::{Path, PathBuf};

    // A link keeps pointing where it did: the file behind it is replaced.
    let mut dest = PathBuf::from(path);
    if let Ok(real) = std::fs::canonicalize(&dest) {
        dest = real;
    } else {
        // Links to a file that is not there yet: follow them to its name.
        let mut hops = 0;
        while let Ok(to) = std::fs::read_link(&dest) {
            hops += 1;
            if hops > 40 {
                return Err(AbundioError::InvalidOperation(format!("{path} is a link that leads back to itself")));
            }
            dest = dest.parent().unwrap_or(Path::new("")).join(to);
        }
    }
    if dest.is_dir() {
        return Err(AbundioError::InvalidOperation(format!("{path} is a folder")));
    }
    let dir = dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    // Named so a `.env*` or `.env.*` ignore rule keeps it out of a commit,
    // should the app die before the rename.
    let temp = dir.join(format!(".env.abundio-{}.tmp", Uuid::new_v4()));

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp).map_err(|e| {
        // The file itself may be writable: say that it is the folder.
        AbundioError::InvalidOperation(format!("Cannot write in the folder {}: {e}. Nothing was written.", dir.display()))
    })?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let placed = written.map_err(AbundioError::from).and_then(|()| {
        std::fs::rename(&temp, &dest).map_err(|e| {
            // Windows says only "Access is denied" for either of these.
            AbundioError::InvalidOperation(format!(
                "Cannot replace {path}: {e}. It may be read-only or open in another program. Nothing was written."
            ))
        })
    });
    if placed.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env_crypto::KEY_LEN;

    const WS: &str = "ws-1";
    const PARENT: &str = "ws-main";
    const PID: &str = "00000000-0000-0000-0000-000000000001";

    fn test_store() -> (EnvVarStore, MasterKey) {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        for id in [WS, PARENT] {
            conn.execute(
                "INSERT INTO workspaces (id, name, root_folder, position, profile_id)
                 VALUES (?1, ?1, '/tmp', 0, ?2)",
                params![id, PID],
            )
            .unwrap();
        }
        (EnvVarStore::new(conn), MasterKey::from_bytes([3u8; KEY_LEN]))
    }

    #[test]
    fn first_upsert_creates_an_injected_default_bundle() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "TOKEN", "abc").unwrap();

        let result = store.list(WS, None, None, Some(&key)).unwrap();
        assert_eq!(result.bundles.len(), 1);
        assert_eq!(result.bundles[0].name, DEFAULT_BUNDLE);
        assert!(result.bundles[0].injected);
        assert_eq!(result.bundles[0].var_count, 1);
    }

    #[test]
    fn list_returns_names_and_sizes_but_never_values() {
        let (store, key) = test_store();
        store
            .upsert(&key, WS, None, DEFAULT_BUNDLE, "TOKEN", "supersecret")
            .unwrap();

        let result = store.list(WS, None, None, Some(&key)).unwrap();
        assert_eq!(result.vars.len(), 1);
        assert_eq!(result.vars[0].name, "TOKEN");
        assert_eq!(result.vars[0].byte_len, "supersecret".len() as i64);
        assert!(!result.vars[0].undecryptable);
        // The serialized payload must not carry the plaintext anywhere.
        let json = serde_json::to_string(&result).unwrap();
        assert!(!json.contains("supersecret"), "list leaked a value: {json}");
    }

    #[test]
    fn upsert_replaces_value_and_preserves_position() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "1").unwrap();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "B", "2").unwrap();
        let before = store.list(WS, None, None, Some(&key)).unwrap();
        let b_pos = before.vars.iter().find(|v| v.name == "B").unwrap().position;

        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "B", "22").unwrap();
        let after = store.list(WS, None, None, Some(&key)).unwrap();
        assert_eq!(after.vars.len(), 2);
        let b = after.vars.iter().find(|v| v.name == "B").unwrap();
        assert_eq!(b.position, b_pos, "position must survive an update");
        assert_eq!(
            store.reveal(&key, WS, None, DEFAULT_BUNDLE, "B").unwrap(),
            "22"
        );
    }

    #[test]
    fn reveal_round_trips_a_multiline_certificate() {
        let (store, key) = test_store();
        let pem = "-----BEGIN CERTIFICATE-----\nMIIDdzCCAl+g\n-----END CERTIFICATE-----\n";
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "CERT", pem).unwrap();
        assert_eq!(
            store.reveal(&key, WS, None, DEFAULT_BUNDLE, "CERT").unwrap(),
            pem
        );
    }

    #[test]
    fn reveal_unknown_name_is_not_found() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "1").unwrap();
        assert!(matches!(
            store.reveal(&key, WS, None, DEFAULT_BUNDLE, "NOPE"),
            Err(AbundioError::NotFound(_))
        ));
    }

    #[test]
    fn bundles_are_independent() {
        let (store, key) = test_store();
        store.create_bundle(WS, None, "production").unwrap();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "URL", "dev").unwrap();
        store.upsert(&key, WS, None, "production", "URL", "prod").unwrap();

        assert_eq!(
            store.reveal(&key, WS, None, DEFAULT_BUNDLE, "URL").unwrap(),
            "dev"
        );
        assert_eq!(
            store.reveal(&key, WS, None, "production", "URL").unwrap(),
            "prod"
        );
    }

    #[test]
    fn only_the_injected_bundle_is_resolved_for_spawn() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "DEV", "1").unwrap();
        store.upsert(&key, WS, None, "production", "PROD", "2").unwrap();

        let pairs = store.resolve_for_spawn(&key, WS, None).unwrap();
        let names: Vec<_> = pairs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["DEV"], "on-demand bundles must not be injected");
    }

    #[test]
    fn set_injected_moves_the_flag() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "DEV", "1").unwrap();
        store.upsert(&key, WS, None, "production", "PROD", "2").unwrap();

        store.set_injected(WS, None, "production").unwrap();
        let pairs = store.resolve_for_spawn(&key, WS, None).unwrap();
        let names: Vec<_> = pairs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["PROD"]);

        let result = store.list(WS, None, None, Some(&key)).unwrap();
        assert_eq!(result.bundles.iter().filter(|b| b.injected).count(), 1);
    }

    #[test]
    fn clear_injected_leaves_nothing_injected() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "DEV", "1").unwrap();

        store.clear_injected(WS).unwrap();

        assert!(store.resolve_for_spawn(&key, WS, None).unwrap().is_empty());
        assert!(!store.has_injected_vars(WS, None).unwrap());
        let result = store.list(WS, None, None, Some(&key)).unwrap();
        assert_eq!(result.bundles.iter().filter(|b| b.injected).count(), 0);
        // The Bundle itself survives — it is still readable on demand.
        assert_eq!(result.bundles.len(), 1);
        assert_eq!(
            store.resolve_bundle(&key, WS, None, DEFAULT_BUNDLE).unwrap().len(),
            1
        );
    }

    #[test]
    fn clear_injected_on_a_worktree_beats_inheritance() {
        let (store, key) = test_store();
        store.upsert(&key, PARENT, None, DEFAULT_BUNDLE, "DEV", "1").unwrap();
        // The worktree inherits the parent's injected Bundle to start with.
        assert_eq!(store.resolve_for_spawn(&key, WS, Some(PARENT)).unwrap().len(), 1);

        store.clear_injected(WS).unwrap();

        assert!(store
            .resolve_for_spawn(&key, WS, Some(PARENT))
            .unwrap()
            .is_empty());
        assert!(!store.has_injected_vars(WS, Some(PARENT)).unwrap());
        // The parent is untouched.
        assert_eq!(store.resolve_for_spawn(&key, PARENT, None).unwrap().len(), 1);
        // Values still resolve through inheritance, on demand.
        assert_eq!(
            store.resolve_bundle(&key, WS, Some(PARENT), DEFAULT_BUNDLE).unwrap().len(),
            1
        );
    }

    // The list shows a placeholder `default` as injected before any variable
    // exists. Turning that off must stick rather than flipping straight back.
    #[test]
    fn clear_injected_sticks_for_a_workspace_with_no_bundles_yet() {
        let (store, key) = test_store();

        store.clear_injected(WS).unwrap();

        let result = store.list(WS, None, None, Some(&key)).unwrap();
        assert_eq!(result.bundles.iter().filter(|b| b.injected).count(), 0);
        // ...and the materialised row can be injected again.
        store.set_injected(WS, None, DEFAULT_BUNDLE).unwrap();
        let after = store.list(WS, None, None, Some(&key)).unwrap();
        assert!(after.bundles.iter().any(|b| b.injected));
    }

    #[test]
    fn budget_is_zero_when_nothing_is_injected() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "1").unwrap();
        store.upsert(&key, WS, None, "production", "B", "2").unwrap();
        store.clear_injected(WS).unwrap();

        // Selecting an on-demand bundle must not measure `default` against the
        // budget — nothing is going into any environment block.
        let result = store.list(WS, None, Some("production"), Some(&key)).unwrap();
        assert_eq!(result.bytes_used, 0);
    }

    // The reason "off" is a stored flag and not just the absence of an injected
    // row: the parent can change its mind afterwards.
    #[test]
    fn a_worktree_opt_out_survives_the_parent_injecting_another_bundle() {
        let (store, key) = test_store();
        store.upsert(&key, PARENT, None, DEFAULT_BUNDLE, "DEV", "1").unwrap();
        store.upsert(&key, PARENT, None, "production", "PROD", "2").unwrap();
        store.clear_injected(WS).unwrap();

        store.set_injected(PARENT, None, "production").unwrap();

        assert!(
            store
                .resolve_for_spawn(&key, WS, Some(PARENT))
                .unwrap()
                .is_empty(),
            "an opted-out worktree must not pick up the parent's new bundle"
        );
        assert!(store.injected_summary(WS, Some(PARENT)).unwrap().is_none());
        // The parent itself is unaffected.
        assert_eq!(
            store.resolve_for_spawn(&key, PARENT, None).unwrap()[0].0,
            "PROD"
        );
    }

    // A worktree may inject a Bundle it only inherits: the row is materialised
    // locally and the parent's values still resolve through inheritance.
    #[test]
    fn injecting_an_inherited_only_bundle_materialises_it() {
        let (store, key) = test_store();
        store.upsert(&key, PARENT, None, DEFAULT_BUNDLE, "DEV", "1").unwrap();
        store.upsert(&key, PARENT, None, "production", "PROD", "2").unwrap();

        store.set_injected(WS, Some(PARENT), "production").unwrap();

        let pairs = store.resolve_for_spawn(&key, WS, Some(PARENT)).unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].0, "PROD");
        // The parent keeps injecting its own choice.
        assert_eq!(
            store.resolve_for_spawn(&key, PARENT, None).unwrap()[0].0,
            "DEV"
        );
    }

    // A stale UI must not silently create an empty bundle and inject it.
    #[test]
    fn injecting_a_name_nobody_can_see_is_not_found() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "1").unwrap();

        assert!(matches!(
            store.set_injected(WS, None, "deleted-elsewhere"),
            Err(AbundioError::NotFound(_))
        ));
        // The original injection is untouched.
        assert_eq!(store.resolve_for_spawn(&key, WS, None).unwrap().len(), 1);
    }

    // Pins the behaviour change from dropping merged_bundles' first-bundle
    // fallback: own rows with no injected flag (written while inheriting an
    // injected parent) inject NOTHING once the parent is out of the picture,
    // rather than silently promoting a Bundle nobody chose. See ADR-0024.
    #[test]
    fn own_bundles_with_no_flag_inject_nothing_without_a_parent() {
        let (store, key) = test_store();
        store.upsert(&key, PARENT, None, DEFAULT_BUNDLE, "DEV", "1").unwrap();
        // Created while inheriting the parent's injected bundle, so injected = 0.
        store.upsert(&key, WS, Some(PARENT), "local", "LOCAL", "2").unwrap();
        assert_eq!(
            store.resolve_for_spawn(&key, WS, Some(PARENT)).unwrap()[0].0,
            "DEV"
        );

        // Parent gone (workspace closed / removed): inherit_from resolves to None.
        assert!(store.resolve_for_spawn(&key, WS, None).unwrap().is_empty());
        assert!(store.injected_summary(WS, None).unwrap().is_none());
    }

    // Creating a bundle is not "choose an environment" — only Inject is.
    #[test]
    fn a_new_bundle_does_not_re_enable_injection() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "1").unwrap();
        store.clear_injected(WS).unwrap();

        store.create_bundle(WS, None, "staging").unwrap();
        store.upsert(&key, WS, None, "staging", "B", "2").unwrap();

        assert!(store.resolve_for_spawn(&key, WS, None).unwrap().is_empty());
    }

    #[test]
    fn set_injected_restores_injection_after_clearing() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "DEV", "1").unwrap();
        store.clear_injected(WS).unwrap();

        store.set_injected(WS, None, DEFAULT_BUNDLE).unwrap();

        let pairs = store.resolve_for_spawn(&key, WS, None).unwrap();
        assert_eq!(pairs.len(), 1);
    }

    #[test]
    fn injected_summary_reports_the_bundle_and_count() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "1").unwrap();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "B", "2").unwrap();

        let summary = store.injected_summary(WS, None).unwrap().unwrap();
        assert_eq!(summary.bundle, DEFAULT_BUNDLE);
        assert_eq!(summary.var_count, 2);
        assert!(!summary.inherited);

        store.clear_injected(WS).unwrap();
        assert!(store.injected_summary(WS, None).unwrap().is_none());
    }

    #[test]
    fn injected_summary_counts_inherited_variables() {
        let (store, key) = test_store();
        store.upsert(&key, PARENT, None, DEFAULT_BUNDLE, "A", "1").unwrap();
        store.upsert(&key, PARENT, None, DEFAULT_BUNDLE, "B", "2").unwrap();
        // An override of one name must not double-count it.
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "B", "own").unwrap();

        let summary = store.injected_summary(WS, Some(PARENT)).unwrap().unwrap();
        assert_eq!(summary.var_count, 2);
    }

    #[test]
    fn resolve_bundle_reads_on_demand_bundles() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, "production", "PROD", "2").unwrap();
        let pairs = store.resolve_bundle(&key, WS, None, "production").unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].0, "PROD");
        assert_eq!(pairs[0].1.as_str(), "2");
    }

    #[test]
    fn resolve_unknown_bundle_is_not_found() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "1").unwrap();
        assert!(matches!(
            store.resolve_bundle(&key, WS, None, "nope"),
            Err(AbundioError::NotFound(_))
        ));
    }

    // ── Inheritance ──

    #[test]
    fn linked_worktree_inherits_parent_bundles_and_vars() {
        let (store, key) = test_store();
        store
            .upsert(&key, PARENT, None, DEFAULT_BUNDLE, "SHARED", "from-parent")
            .unwrap();
        store.upsert(&key, PARENT, None, "production", "PROD", "p").unwrap();

        let result = store.list(WS, Some(PARENT), None, Some(&key)).unwrap();
        let names: Vec<_> = result.bundles.iter().map(|b| b.name.as_str()).collect();
        assert!(names.contains(&DEFAULT_BUNDLE));
        assert!(names.contains(&"production"));
        assert!(result.bundles.iter().all(|b| b.inherited));

        assert_eq!(result.vars.len(), 1);
        assert_eq!(result.vars[0].name, "SHARED");
        assert!(result.vars[0].inherited);
    }

    #[test]
    fn own_variable_overrides_inherited_one() {
        let (store, key) = test_store();
        store
            .upsert(&key, PARENT, None, DEFAULT_BUNDLE, "URL", "parent")
            .unwrap();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "URL", "child").unwrap();

        let result = store.list(WS, Some(PARENT), None, Some(&key)).unwrap();
        assert_eq!(result.vars.len(), 1, "override must not duplicate the row");
        assert!(!result.vars[0].inherited);

        let pairs = store.resolve_for_spawn(&key, WS, Some(PARENT)).unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].1.as_str(), "child");
    }

    /// Regression: overriding a variable from a linked worktree used to
    /// materialise a local `default` bundle marked injected, which then shadowed
    /// the inherited injected bundle and left the worktree with NO variables.
    #[test]
    fn overriding_from_a_worktree_keeps_the_inherited_bundle_injected() {
        let (store, key) = test_store();
        // The parent's injected bundle is deliberately NOT called "default".
        store.upsert(&key, PARENT, None, "production", "A", "parent").unwrap();
        store.set_injected(PARENT, None, "production").unwrap();

        // Before the override the worktree sees the parent's variables.
        let before = store.resolve_for_spawn(&key, WS, Some(PARENT)).unwrap();
        assert_eq!(before.len(), 1);

        // Overriding one variable must not silently empty the environment.
        store.upsert(&key, WS, None, "production", "A", "child").unwrap();

        let after = store.resolve_for_spawn(&key, WS, Some(PARENT)).unwrap();
        let names: Vec<_> = after.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["A"], "worktree lost its environment");
        assert_eq!(after[0].1.as_str(), "child");

        let listed = store.list(WS, Some(PARENT), None, Some(&key)).unwrap();
        assert_eq!(
            listed.bundles.iter().filter(|b| b.injected).count(),
            1,
            "exactly one bundle may read as injected"
        );
        assert_eq!(
            listed.bundles.iter().find(|b| b.injected).unwrap().name,
            "production"
        );
    }

    #[test]
    fn resolve_orders_inherited_before_own() {
        let (store, key) = test_store();
        store.upsert(&key, PARENT, None, DEFAULT_BUNDLE, "P", "1").unwrap();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "C", "2").unwrap();

        let pairs = store.resolve_for_spawn(&key, WS, Some(PARENT)).unwrap();
        let names: Vec<_> = pairs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["P", "C"]);
    }

    #[test]
    fn reveal_falls_back_to_the_inherited_value() {
        let (store, key) = test_store();
        store
            .upsert(&key, PARENT, None, DEFAULT_BUNDLE, "ONLY_PARENT", "p")
            .unwrap();
        assert_eq!(
            store
                .reveal(&key, WS, Some(PARENT), DEFAULT_BUNDLE, "ONLY_PARENT")
                .unwrap(),
            "p"
        );
    }

    /// Editing an inherited value writes an own Bundle + row rather than
    /// mutating the parent's.
    #[test]
    fn overriding_an_inherited_bundle_creates_an_own_copy() {
        let (store, key) = test_store();
        store
            .upsert(&key, PARENT, None, "production", "URL", "parent")
            .unwrap();
        store.upsert(&key, WS, None, "production", "URL", "child").unwrap();

        assert_eq!(
            store.reveal(&key, PARENT, None, "production", "URL").unwrap(),
            "parent",
            "the parent's value must be untouched"
        );
        assert_eq!(
            store.reveal(&key, WS, None, "production", "URL").unwrap(),
            "child"
        );
    }

    // ── Failure modes ──

    #[test]
    fn undecryptable_rows_are_flagged_and_skipped_not_fatal() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "GOOD", "ok").unwrap();
        // Simulate a database restored onto a machine without the key.
        {
            let conn = store.conn.lock().unwrap();
            let bundle_id: String = conn
                .query_row(
                    "SELECT id FROM workspace_env_bundles WHERE workspace_id = ?1",
                    params![WS],
                    |r| r.get(0),
                )
                .unwrap();
            conn.execute(
                "INSERT INTO workspace_env_vars (id, bundle_id, name, nonce, ciphertext)
                 VALUES ('bad', ?1, 'BAD', X'000102030405060708090a0b',
                         X'deadbeefdeadbeefdeadbeefdeadbeefdeadbeef')",
                params![bundle_id],
            )
            .unwrap();
        }

        let result = store.list(WS, None, None, Some(&key)).unwrap();
        let bad = result.vars.iter().find(|v| v.name == "BAD").unwrap();
        assert!(bad.undecryptable);
        let good = result.vars.iter().find(|v| v.name == "GOOD").unwrap();
        assert!(!good.undecryptable);

        // Spawn resolution must survive the bad row.
        let pairs = store.resolve_for_spawn(&key, WS, None).unwrap();
        let names: Vec<_> = pairs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["GOOD"]);
    }

    #[test]
    fn upsert_rejects_invalid_and_reserved_names() {
        let (store, key) = test_store();
        for bad in ["1FOO", "FOO-BAR", "ABUNDIO_PTY_ID", "ZDOTDIR", ""] {
            assert!(
                store.upsert(&key, WS, None, DEFAULT_BUNDLE, bad, "x").is_err(),
                "{bad:?} should be rejected"
            );
        }
    }

    #[test]
    fn upsert_rejects_oversize_value() {
        let (store, key) = test_store();
        let huge = "x".repeat(env_crypto::MAX_VALUE_BYTES + 1);
        assert!(store.upsert(&key, WS, None, DEFAULT_BUNDLE, "BIG", &huge).is_err());
    }

    #[test]
    fn upsert_many_is_atomic() {
        let (store, key) = test_store();
        let entries = vec![
            EnvVarInput {
                name: "OK1".into(),
                value: "1".into(),
            },
            EnvVarInput {
                name: "1BAD".into(),
                value: "2".into(),
            },
            EnvVarInput {
                name: "OK2".into(),
                value: "3".into(),
            },
        ];
        assert!(store.upsert_many(&key, WS, None, DEFAULT_BUNDLE, &entries).is_err());

        let result = store.list(WS, None, None, Some(&key)).unwrap();
        assert_eq!(result.vars.len(), 0, "a failed import must write nothing");
    }

    #[test]
    fn upsert_many_writes_all_on_success() {
        let (store, key) = test_store();
        let entries = vec![
            EnvVarInput {
                name: "A".into(),
                value: "1".into(),
            },
            EnvVarInput {
                name: "B".into(),
                value: "2".into(),
            },
        ];
        store.upsert_many(&key, WS, None, DEFAULT_BUNDLE, &entries).unwrap();
        assert_eq!(store.list(WS, None, None, Some(&key)).unwrap().vars.len(), 2);
    }

    // ── Bundle lifecycle ──

    #[test]
    fn cannot_delete_the_last_bundle() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "1").unwrap();
        assert!(matches!(
            store.delete_bundle(WS, DEFAULT_BUNDLE),
            Err(AbundioError::InvalidOperation(_))
        ));
    }

    #[test]
    fn deleting_the_injected_bundle_promotes_another() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "1").unwrap();
        store.upsert(&key, WS, None, "production", "B", "2").unwrap();

        store.delete_bundle(WS, DEFAULT_BUNDLE).unwrap();
        let result = store.list(WS, None, None, Some(&key)).unwrap();
        assert_eq!(result.bundles.len(), 1);
        assert_eq!(result.bundles[0].name, "production");
        assert!(
            result.bundles[0].injected,
            "a workspace must always have an injected bundle"
        );
    }

    #[test]
    fn deleting_a_bundle_removes_its_variables() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "1").unwrap();
        store.upsert(&key, WS, None, "production", "B", "2").unwrap();
        store.delete_bundle(WS, "production").unwrap();

        let conn = store.conn.lock().unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM workspace_env_vars", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn create_bundle_rejects_duplicates_and_bad_names() {
        let (store, _key) = test_store();
        store.create_bundle(WS, None, "production").unwrap();
        assert!(store.create_bundle(WS, None, "production").is_err());
        assert!(store.create_bundle(WS, None, "has space").is_err());
        assert!(store.create_bundle(WS, None, "").is_err());
    }

    #[test]
    fn rename_bundle_moves_variables_with_it() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, "staging", "A", "1").unwrap();
        store.rename_bundle(WS, "staging", "preprod").unwrap();

        assert_eq!(store.reveal(&key, WS, None, "preprod", "A").unwrap(), "1");
        assert!(store.resolve_bundle(&key, WS, None, "staging").is_err());
    }

    #[test]
    fn rename_bundle_rejects_a_name_already_in_use() {
        let (store, _key) = test_store();
        store.create_bundle(WS, None, "a").unwrap();
        store.create_bundle(WS, None, "b").unwrap();
        assert!(store.rename_bundle(WS, "a", "b").is_err());
    }

    #[test]
    fn delete_removes_only_the_named_variable() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "1").unwrap();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "B", "2").unwrap();
        store.delete(WS, DEFAULT_BUNDLE, "A").unwrap();

        let result = store.list(WS, None, None, Some(&key)).unwrap();
        assert_eq!(result.vars.len(), 1);
        assert_eq!(result.vars[0].name, "B");
    }

    #[test]
    fn reorder_sets_positions_in_the_given_order() {
        let (store, key) = test_store();
        for name in ["A", "B", "C"] {
            store.upsert(&key, WS, None, DEFAULT_BUNDLE, name, "x").unwrap();
        }
        store
            .reorder(
                WS,
                DEFAULT_BUNDLE,
                &["C".to_string(), "B".to_string(), "A".to_string()],
            )
            .unwrap();

        let result = store.list(WS, None, None, Some(&key)).unwrap();
        let names: Vec<_> = result.vars.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, vec!["C", "B", "A"]);
    }

    #[test]
    fn bytes_used_reflects_the_injected_bundle_only() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "12345").unwrap();
        store
            .upsert(&key, WS, None, "production", "B", &"x".repeat(1000))
            .unwrap();

        let result = store.list(WS, None, None, Some(&key)).unwrap();
        // Reported in the SAME units the spawn path spends, so the add form
        // cannot accept a variable that `build_env_injection` would then drop.
        assert_eq!(result.bytes_used, env_crypto::injection_cost(1, 5) as i64);
        assert_eq!(result.bytes_budget, env_crypto::MAX_INJECTED_BYTES as i64);
    }

    #[test]
    fn empty_workspace_lists_a_virtual_default_bundle() {
        let (store, key) = test_store();
        let result = store.list(WS, None, None, Some(&key)).unwrap();
        assert_eq!(result.bundles.len(), 1);
        assert_eq!(result.bundles[0].name, DEFAULT_BUNDLE);
        assert!(result.bundles[0].injected);
        assert_eq!(result.selected_bundle, DEFAULT_BUNDLE);
        assert!(result.vars.is_empty());
    }

    #[test]
    fn bundle_names_include_inherited_ones() {
        let (store, key) = test_store();
        store.upsert(&key, PARENT, None, "production", "A", "1").unwrap();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "B", "2").unwrap();

        let mut names = store.bundle_names(WS, Some(PARENT)).unwrap();
        names.sort();
        assert_eq!(names, vec!["default", "production"]);
    }

    /// Guards the credential-store short circuit: a Workspace with nothing to
    /// inject must be answerable WITHOUT a key, or opening the very first
    /// terminal would prompt for Keychain access and mint a key the user never
    /// asked for.
    #[test]
    fn has_injected_vars_answers_without_a_key() {
        let (store, key) = test_store();
        assert!(!store.has_injected_vars(WS, None).unwrap());
        assert!(!store.has_injected_vars(WS, Some(PARENT)).unwrap());

        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "A", "1").unwrap();
        assert!(store.has_injected_vars(WS, None).unwrap());
    }

    /// An on-demand bundle is not injected, so it must not drag the credential
    /// store into the spawn path either.
    #[test]
    fn has_injected_vars_ignores_on_demand_bundles() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, "production", "A", "1").unwrap();
        store.create_bundle(WS, None, "other").unwrap();
        store.set_injected(WS, None, "other").unwrap();
        assert!(
            !store.has_injected_vars(WS, None).unwrap(),
            "only the injected bundle's contents count"
        );
    }

    #[test]
    fn has_injected_vars_sees_inherited_rows() {
        let (store, key) = test_store();
        store
            .upsert(&key, PARENT, None, DEFAULT_BUNDLE, "A", "1")
            .unwrap();
        assert!(store.has_injected_vars(WS, Some(PARENT)).unwrap());
    }

    #[test]
    fn resolve_for_spawn_is_empty_for_a_workspace_with_nothing() {
        let (store, key) = test_store();
        assert!(store.resolve_for_spawn(&key, WS, None).unwrap().is_empty());
    }

    // ── Prefix peek ──

    #[test]
    fn prefix_of_takes_four_characters_only_from_a_longer_value() {
        assert_eq!(prefix_of(b"sk-live-abcdef").as_deref(), Some("sk-l"));
        // Four characters is the whole value: no safe prefix.
        assert_eq!(prefix_of(b"abcd"), None);
        assert_eq!(prefix_of(b"abc"), None);
        assert_eq!(prefix_of(b""), None);
        // Five is one character of concealment, which is not concealment.
        assert_eq!(prefix_of(b"abcde").as_deref(), Some("abcd"));
    }

    #[test]
    fn prefix_of_counts_characters_not_bytes() {
        // Four two-byte characters, then more. A byte slice would split one.
        assert_eq!(prefix_of("ünïcödé".as_bytes()).as_deref(), Some("ünïc"));
    }

    #[test]
    fn prefix_of_refuses_leading_whitespace_and_control_characters() {
        assert_eq!(prefix_of(b" secret").as_deref(), None);
        assert_eq!(prefix_of(b"\nabcdef").as_deref(), None);
        assert_eq!(prefix_of(b"\tabcdef").as_deref(), None);
        // Not valid UTF-8: nothing to show.
        assert_eq!(prefix_of(&[0xff, 0xfe, 0xfd, 0xfc, 0xfb]), None);
    }

    // ── Empty values ──

    /// An empty value is a real value, not an absent variable, so it must
    /// survive the whole round trip to the spawn path as `NAME=""`.
    #[test]
    fn an_empty_value_round_trips_through_the_store() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "EMPTY", "").unwrap();

        let pairs = store.resolve_for_spawn(&key, WS, None).unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].0, "EMPTY");
        assert_eq!(pairs[0].1.as_str(), "");

        let meta = &store.list(WS, None, None, Some(&key)).unwrap().vars[0];
        assert_eq!(meta.byte_len, 0);
        assert!(!meta.undecryptable, "an empty value is readable");
        assert_eq!(meta.prefix, None, "nothing to peek at");
    }

    #[test]
    fn list_carries_the_prefix_and_never_the_value() {
        let (store, key) = test_store();
        store
            .upsert(&key, WS, None, DEFAULT_BUNDLE, "TOKEN", "sk-live-abcdef")
            .unwrap();
        let meta = &store.list(WS, None, None, Some(&key)).unwrap().vars[0];
        assert_eq!(meta.prefix.as_deref(), Some("sk-l"));
        assert_eq!(meta.byte_len, "sk-live-abcdef".len() as i64);
    }

    #[test]
    fn without_a_key_there_is_no_prefix() {
        let (store, key) = test_store();
        store
            .upsert(&key, WS, None, DEFAULT_BUNDLE, "TOKEN", "sk-live-abcdef")
            .unwrap();
        let meta = &store.list(WS, None, None, None).unwrap().vars[0];
        assert_eq!(meta.prefix, None);
        assert!(meta.undecryptable);
    }

    #[test]
    fn an_empty_value_exports_to_an_empty_quoted_string() {
        let (store, key) = test_store();
        store.upsert(&key, WS, None, DEFAULT_BUNDLE, "EMPTY", "").unwrap();
        let text = store.export_bundle(&key, WS, DEFAULT_BUNDLE, "proj", 0).unwrap();
        assert!(text.contains("EMPTY=\"\"\n"), "{text}");
    }

    #[test]
    fn export_writes_own_rows_only() {
        let (store, key) = test_store();
        store
            .upsert(&key, PARENT, None, DEFAULT_BUNDLE, "INHERITED", "from-main")
            .unwrap();
        store
            .upsert(&key, WS, None, DEFAULT_BUNDLE, "OWN", "from-linked")
            .unwrap();

        let text = store.export_bundle(&key, WS, DEFAULT_BUNDLE, "proj", 0).unwrap();
        assert!(text.contains("OWN=\"from-linked\""), "{text}");
        assert!(
            !text.contains("INHERITED"),
            "a linked worktree export must not carry the primary's secrets: {text}"
        );
        assert!(text.starts_with("# Abundio environment export — proj / default"));
    }

    #[test]
    fn export_refuses_rather_than_omitting_an_unreadable_row() {
        let (store, key) = test_store();
        store
            .upsert(&key, WS, None, DEFAULT_BUNDLE, "GOOD", "ok")
            .unwrap();
        store
            .upsert(&key, WS, None, DEFAULT_BUNDLE, "BAD", "also-ok")
            .unwrap();

        // A different key cannot open either row.
        let wrong = MasterKey::from_bytes([9u8; KEY_LEN]);
        let err = store
            .export_bundle(&wrong, WS, DEFAULT_BUNDLE, "proj", 0)
            .unwrap_err();
        let message = err.to_string();
        assert!(message.contains("Nothing was written"), "{message}");
    }

    #[test]
    fn export_quotes_values_so_they_parse_back() {
        let (store, key) = test_store();
        let pem = "-----BEGIN-----\nline \"quoted\"\n	indented\\back";
        store
            .upsert(&key, WS, None, DEFAULT_BUNDLE, "CERT", pem)
            .unwrap();
        let text = store.export_bundle(&key, WS, DEFAULT_BUNDLE, "proj", 0).unwrap();
        // Same escaping `parseDotenv` decodes: no raw newline inside the line.
        assert!(text.contains("CERT=\"-----BEGIN-----\\nline \\\"quoted\\\"\\n\\tindented\\\\back\""), "{text}");
        assert_eq!(text.lines().count(), 2, "header plus one value line");
    }

    #[test]
    fn export_of_an_unknown_bundle_is_not_found() {
        let (store, key) = test_store();
        assert!(store.export_bundle(&key, WS, "nope", "proj", 0).is_err());
    }

    // A Workspace name is user data and lands in a comment line. A newline in
    // it would end the comment and turn the rest of the name into a variable
    // that `parseDotenv` then imports.
    #[test]
    fn export_header_stays_one_line_whatever_the_names_contain() {
        let none: Vec<(String, Zeroizing<String>)> = Vec::new();
        let text = render_dotenv("proj\nEVIL=1", "def\r\nault", &none, 0);
        // One line, and it is a comment: `EVIL=1` may appear in it, but only
        // after the `#`, so a dotenv reader skips it.
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.starts_with("# "), "{text}");
    }

    /// The file holds plaintext credentials, so it must never be world-readable
    /// — including when the user picks a path that already exists.
    #[cfg(unix)]
    #[test]
    fn export_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.env");
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        write_secret_file(path.to_str().unwrap(), b"NAME=\"v\"\n").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "exported secrets must not be world-readable");
        assert_eq!(std::fs::read(&path).unwrap(), b"NAME=\"v\"\n");
        assert_eq!(names_in(dir.path()), ["out.env"], "no temporary file stays behind");
    }

    fn names_in(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn an_export_that_cannot_be_written_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        assert!(write_secret_file(dir.path().join("gone/out.env").to_str().unwrap(), b"x").is_err());

        // The name of a folder: refused, and the folder is untouched.
        let taken = dir.path().join("taken");
        std::fs::create_dir(&taken).unwrap();
        std::fs::write(taken.join("keep"), b"k").unwrap();
        assert!(write_secret_file(taken.to_str().unwrap(), b"x").is_err());
        assert_eq!(names_in(dir.path()), ["taken"]);
        assert_eq!(names_in(&taken), ["keep"]);
    }

    /// Nothing can be made in the folder, so the write fails: the file already
    /// there must keep its text.
    #[cfg(unix)]
    #[test]
    fn a_failed_export_keeps_the_file_that_was_there() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.env");
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        // Root may write anywhere: then there is no failure to test.
        let root = std::fs::write(dir.path().join("probe"), b"").is_ok();
        let result = write_secret_file(path.to_str().unwrap(), b"new");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        if !root {
            let e = result.unwrap_err().to_string();
            assert!(e.contains(dir.path().to_str().unwrap()), "names the folder: {e}");
            assert_eq!(std::fs::read(&path).unwrap(), b"old");
            assert_eq!(names_in(dir.path()), ["out.env"]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_export_onto_a_link_replaces_the_file_behind_it() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real.env"), dir.path().join("link.env"));
        std::fs::write(&real, b"old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_secret_file(link.to_str().unwrap(), b"new").unwrap();
        assert_eq!(std::fs::read(&real).unwrap(), b"new");
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());

        // A link to a file that is gone, relative to the link's own folder.
        let gone = dir.path().join("gone.env");
        std::os::unix::fs::symlink("target.env", &gone).unwrap();
        write_secret_file(gone.to_str().unwrap(), b"new").unwrap();
        assert_eq!(std::fs::read(dir.path().join("target.env")).unwrap(), b"new");
        assert!(std::fs::symlink_metadata(&gone).unwrap().file_type().is_symlink());

        // Through a second link: neither link is replaced.
        let (first, second) = (dir.path().join("first.env"), dir.path().join("second.env"));
        std::os::unix::fs::symlink("second.env", &first).unwrap();
        std::os::unix::fs::symlink("last.env", &second).unwrap();
        write_secret_file(first.to_str().unwrap(), b"new").unwrap();
        assert!(std::fs::symlink_metadata(&second).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read(dir.path().join("last.env")).unwrap(), b"new");

        // A link to itself ends in an error.
        let looped = dir.path().join("loop.env");
        std::os::unix::fs::symlink("loop.env", &looped).unwrap();
        assert!(write_secret_file(looped.to_str().unwrap(), b"new").is_err());
    }

    #[test]
    fn format_timestamp_renders_a_known_instant() {
        assert_eq!(format_timestamp(0), "1970-01-01T00:00:00Z");
        // 2024-02-29T12:34:56Z — a leap day, so the civil-date maths is probed.
        assert_eq!(format_timestamp(1_709_210_096), "2024-02-29T12:34:56Z");
    }}
