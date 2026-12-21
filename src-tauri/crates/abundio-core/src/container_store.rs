//! What the Host remembers of each **Container workspace** (ADR-0071): the
//! `workspace_containers` table, one row per Workspace that was ever switched
//! to run in a container. Kept in the Host's own database, beside its
//! Workspaces, and removed with them (`ON DELETE CASCADE`).

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::error::AbundioError;
use crate::workspace_store::WorkspaceStore;

/// Where a container's image came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    /// The project's own dev container setup.
    Project,
    /// Abundio's **Default image**.
    Default,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Source::Project => "project",
            Source::Default => "default",
        }
    }
    fn parse(s: &str) -> Option<Source> {
        match s {
            "project" => Some(Source::Project),
            "default" => Some(Source::Default),
            _ => None,
        }
    }
}

/// What a Container workspace does with a port it has not seen before. A
/// Workspace switched to a container from now on starts on `Ask`
/// (`Containers::set_enabled`); one with nothing stored, from before, keeps
/// `Forward`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PortPolicy {
    /// Forward it (what a Workspace with nothing stored does).
    #[default]
    Forward,
    /// Ask the user first.
    Ask,
    /// Never forward it unless switched on.
    Never,
}

/// A Container workspace's Port forward choices.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortSettings {
    #[serde(default)]
    pub policy: PortPolicy,
    /// Container port → forwarded or not, as the user chose.
    #[serde(default)]
    pub choices: std::collections::BTreeMap<u16, bool>,
}

impl PortSettings {
    /// Whether `port` is forwarded; `None`: the user is still to be asked.
    pub fn forwarded(&self, port: u16) -> Option<bool> {
        match self.choices.get(&port) {
            Some(on) => Some(*on),
            None => match self.policy {
                PortPolicy::Forward => Some(true),
                PortPolicy::Never => Some(false),
                PortPolicy::Ask => None,
            },
        }
    }
}

/// The `settings` key of the Host's default Container firewall.
pub const DEFAULT_FIREWALL_KEY: &str = "container_firewall_default";

/// One Workspace's container record.
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerRow {
    pub workspace_id: String,
    pub enabled: bool,
    pub source: Option<Source>,
    /// The container's name, once made.
    pub container: Option<String>,
    /// The image it was made from.
    pub image: Option<String>,
    /// Copy the user's own Agent skills in each time it starts (on unless
    /// switched off).
    pub copy_skills: bool,
    /// Copy the Host's MCP servers in each time it starts (ADR-0075; on
    /// unless switched off).
    pub copy_mcp: bool,
    /// The Container workspace whose Agent made this one (ADR-0072).
    pub made_by: Option<String>,
    /// The **Container owner** whose container this Workspace runs in
    /// (ADR-0084); `None`: its own.
    pub shares_with: Option<String>,
    /// What the container's Docker names come from; `None`: this
    /// Workspace's id. Kept when ownership passes on.
    pub docker_key: Option<String>,
}

impl ContainerRow {
    /// What this record's container's Docker names come from.
    pub fn key(&self) -> &str {
        self.docker_key.as_deref().unwrap_or(&self.workspace_id)
    }
}

impl Default for ContainerRow {
    fn default() -> Self {
        ContainerRow {
            workspace_id: String::new(),
            enabled: false,
            source: None,
            container: None,
            image: None,
            copy_skills: true,
            copy_mcp: true,
            made_by: None,
            shares_with: None,
            docker_key: None,
        }
    }
}

fn read_row(row: &rusqlite::Row) -> rusqlite::Result<ContainerRow> {
    Ok(ContainerRow {
        workspace_id: row.get(0)?,
        enabled: row.get::<_, i64>(1)? != 0,
        source: row.get::<_, Option<String>>(2)?.as_deref().and_then(Source::parse),
        container: row.get(3)?,
        image: row.get(4)?,
        copy_skills: row.get::<_, i64>(5)? != 0,
        made_by: row.get(6)?,
        copy_mcp: row.get::<_, i64>(7)? != 0,
        shares_with: row.get(8)?,
        docker_key: row.get(9)?,
    })
}

fn with_conn<T>(
    store: &WorkspaceStore,
    f: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>,
) -> Result<T, AbundioError> {
    let conn = store.conn.lock().unwrap();
    f(&conn).map_err(AbundioError::Db)
}

const COLUMNS: &str = "workspace_id, enabled, source, container, image, copy_skills, made_by, copy_mcp, shares_with, docker_key";

impl WorkspaceStore {
    /// A Workspace's container record; `None`: never switched on.
    pub fn container_row(&self, workspace_id: &str) -> Result<Option<ContainerRow>, AbundioError> {
        with_conn(self, |conn| {
            conn.query_row(
                &format!("SELECT {COLUMNS} FROM workspace_containers WHERE workspace_id = ?1"),
                [workspace_id],
                read_row,
            )
            .optional()
        })
    }

    /// Every container record (removing containers whose Workspace is gone,
    /// quitting).
    pub fn container_rows(&self) -> Result<Vec<ContainerRow>, AbundioError> {
        with_conn(self, |conn| {
            let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM workspace_containers"))?;
            let rows = stmt.query_map([], read_row)?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    /// Record that a container of `workspace_id` has `path` mounted writable.
    pub fn record_container_writable(&self, workspace_id: &str, path: &str) -> Result<(), AbundioError> {
        with_conn(self, |conn| {
            conn.execute(
                "INSERT OR IGNORE INTO container_writable_dirs (path, workspace_id) VALUES (?1, ?2)",
                rusqlite::params![path, workspace_id],
            )?;
            Ok(())
        })
    }

    /// Every folder a container has ever had mounted writable.
    pub fn container_writable_dirs(&self) -> Result<Vec<String>, AbundioError> {
        with_conn(self, |conn| {
            let mut stmt = conn.prepare("SELECT path FROM container_writable_dirs")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// A Workspace's own Container firewall; `None`: the Host's default.
    pub fn container_firewall(&self, workspace_id: &str) -> Result<Option<crate::container_firewall::Firewall>, AbundioError> {
        let text: Option<String> = with_conn(self, |conn| {
            conn.query_row("SELECT firewall FROM workspace_containers WHERE workspace_id = ?1", [workspace_id], |r| r.get(0))
                .optional()
                .map(Option::flatten)
        })?;
        Ok(text.and_then(|t| serde_json::from_str(&t).ok()))
    }

    /// Give a Workspace its own Container firewall, or (`None`) the Host's
    /// default again.
    pub fn set_container_firewall(
        &self,
        workspace_id: &str,
        firewall: Option<&crate::container_firewall::Firewall>,
    ) -> Result<(), AbundioError> {
        let text = firewall.map(|f| serde_json::to_string(f).expect("serialisable"));
        with_conn(self, |conn| {
            conn.execute(
                "INSERT INTO workspace_containers (workspace_id, firewall) VALUES (?1, ?2)
                 ON CONFLICT(workspace_id) DO UPDATE SET firewall = excluded.firewall, updated_at = unixepoch()",
                rusqlite::params![workspace_id, text],
            )?;
            Ok(())
        })
    }

    /// The Host's default Container firewall (Open when never set).
    pub fn default_firewall(&self) -> Result<crate::container_firewall::Firewall, AbundioError> {
        Ok(self.get_setting(DEFAULT_FIREWALL_KEY)?.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
    }

    pub fn set_default_firewall(&self, firewall: &crate::container_firewall::Firewall) -> Result<(), AbundioError> {
        self.set_setting(DEFAULT_FIREWALL_KEY, &serde_json::to_string(firewall).expect("serialisable"))
    }

    /// A Workspace's Port forward choices.
    pub fn container_ports(&self, workspace_id: &str) -> Result<PortSettings, AbundioError> {
        let text: Option<String> = with_conn(self, |conn| {
            conn.query_row("SELECT ports FROM workspace_containers WHERE workspace_id = ?1", [workspace_id], |r| r.get(0))
                .optional()
                .map(Option::flatten)
        })?;
        Ok(text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
    }

    /// Whether a Workspace has Port forward choices stored at all.
    pub fn container_ports_stored(&self, workspace_id: &str) -> Result<bool, AbundioError> {
        with_conn(self, |conn| {
            Ok(conn
                .query_row("SELECT ports IS NOT NULL FROM workspace_containers WHERE workspace_id = ?1", [workspace_id], |r| r.get(0))
                .optional()?
                .unwrap_or(false))
        })
    }

    pub fn set_container_ports(&self, workspace_id: &str, ports: &PortSettings) -> Result<(), AbundioError> {
        let text = serde_json::to_string(ports).expect("serialisable");
        with_conn(self, |conn| {
            conn.execute(
                "INSERT INTO workspace_containers (workspace_id, ports) VALUES (?1, ?2)
                 ON CONFLICT(workspace_id) DO UPDATE SET ports = excluded.ports, updated_at = unixepoch()",
                rusqlite::params![workspace_id, text],
            )?;
            Ok(())
        })
    }

    /// Whether a Workspace's panes run in a container.
    pub fn container_enabled(&self, workspace_id: &str) -> Result<bool, AbundioError> {
        Ok(self.container_row(workspace_id)?.is_some_and(|r| r.enabled))
    }

    /// The **Container's context** (ADR-0085) of the container this record
    /// owns: `(context, unknown)`, where `unknown` marks a container from
    /// before contexts were recorded, still to be looked for.
    pub fn container_context(&self, workspace_id: &str) -> Result<(Option<String>, bool), AbundioError> {
        with_conn(self, |conn| {
            conn.query_row(
                "SELECT docker_context, docker_context_unknown FROM workspace_containers WHERE workspace_id = ?1",
                [workspace_id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)? != 0)),
            )
            .optional()
            .map(|o| o.unwrap_or((None, false)))
        })
    }

    /// Record (or, with `None`, forget) the container's context. Either way
    /// it is no longer unknown. A record not written yet is left alone.
    pub fn set_container_context(&self, workspace_id: &str, context: Option<&str>) -> Result<(), AbundioError> {
        self.put_container_context(workspace_id, context, false)
    }

    /// Write both halves of `container_context` (a hand-over carries them).
    pub fn put_container_context(
        &self,
        workspace_id: &str,
        context: Option<&str>,
        unknown: bool,
    ) -> Result<(), AbundioError> {
        with_conn(self, |conn| {
            conn.execute(
                "UPDATE workspace_containers SET docker_context = ?2, docker_context_unknown = ?3 WHERE workspace_id = ?1",
                rusqlite::params![workspace_id, context, unknown as i64],
            )?;
            Ok(())
        })
    }

    /// Every recorded context with the Workspaces whose container is there,
    /// for Settings ▸ Containers: `(workspace name, context)`, owners only.
    pub fn container_contexts(&self) -> Result<Vec<(String, String)>, AbundioError> {
        with_conn(self, |conn| {
            let mut stmt = conn.prepare(
                "SELECT w.name, c.docker_context FROM workspace_containers c JOIN workspaces w ON w.id = c.workspace_id
                 WHERE c.shares_with IS NULL AND c.docker_context IS NOT NULL ORDER BY w.name COLLATE NOCASE",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    /// Write a whole record (made if missing).
    pub fn put_container_row(&self, row: &ContainerRow) -> Result<(), AbundioError> {
        with_conn(self, |conn| {
            conn.execute(
                "INSERT INTO workspace_containers (workspace_id, enabled, source, container, image, copy_skills, made_by, copy_mcp, shares_with, docker_key, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, unixepoch())
                 ON CONFLICT(workspace_id) DO UPDATE SET
                   enabled = excluded.enabled, source = excluded.source, container = excluded.container,
                   image = excluded.image, copy_skills = excluded.copy_skills, made_by = excluded.made_by,
                   copy_mcp = excluded.copy_mcp, shares_with = excluded.shares_with,
                   docker_key = excluded.docker_key, updated_at = unixepoch()",
                rusqlite::params![
                    row.workspace_id,
                    row.enabled as i64,
                    row.source.map(Source::as_str),
                    row.container,
                    row.image,
                    row.copy_skills as i64,
                    row.made_by,
                    row.copy_mcp as i64,
                    row.shares_with,
                    row.docker_key,
                ],
            )?;
            Ok(())
        })
    }

    /// A Workspace's name (the container's folder name on Windows).
    pub fn workspace_name(&self, workspace_id: &str) -> Result<Option<String>, AbundioError> {
        with_conn(self, |conn| {
            conn.query_row("SELECT name FROM workspaces WHERE id = ?1", [workspace_id], |r| r.get(0)).optional()
        })
    }

    /// The **Container owner** of a Workspace's container (ADR-0084): the
    /// Workspace its record shares with, else itself.
    pub fn container_owner(&self, workspace_id: &str) -> Result<String, AbundioError> {
        Ok(self.container_row(workspace_id)?.and_then(|r| r.shares_with).unwrap_or_else(|| workspace_id.to_string()))
    }

    /// The Workspaces that run in `owner`'s container besides the owner,
    /// oldest Workspace first.
    pub fn container_members(&self, owner: &str) -> Result<Vec<String>, AbundioError> {
        with_conn(self, |conn| {
            let mut stmt = conn.prepare(
                "SELECT c.workspace_id FROM workspace_containers c LEFT JOIN workspaces w ON w.id = c.workspace_id
                 WHERE c.shares_with = ?1 AND c.enabled = 1 ORDER BY w.created_at, w.rowid, c.workspace_id",
            )?;
            let ids = stmt.query_map([owner], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
            Ok(ids)
        })
    }

    /// Every Workspace of `workspace_id`'s container, the owner first.
    pub fn container_group(&self, workspace_id: &str) -> Result<Vec<String>, AbundioError> {
        let owner = self.container_owner(workspace_id)?;
        let mut all = vec![owner.clone()];
        all.extend(self.container_members(&owner)?);
        Ok(all)
    }

    /// Whether any record's container still carries Docker names from `key`
    /// (a **Profile container**'s too, while no Workspace is in it).
    pub fn container_key_in_use(&self, key: &str) -> Result<bool, AbundioError> {
        with_conn(self, |conn| {
            Ok(conn
                .query_row(
                    "SELECT 1 FROM workspace_containers WHERE COALESCE(docker_key, workspace_id) = ?1 AND shares_with IS NULL
                     UNION ALL SELECT 1 FROM profile_containers WHERE docker_key = ?1 LIMIT 1",
                    [key],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        })
    }

    /// The Container workspaces made by `maker`'s Agents (ADR-0072).
    pub fn containers_made_by(&self, maker: &str) -> Result<Vec<String>, AbundioError> {
        with_conn(self, |conn| {
            let mut stmt =
                conn.prepare("SELECT workspace_id FROM workspace_containers WHERE made_by = ?1 AND enabled = 1")?;
            let ids = stmt.query_map([maker], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
            Ok(ids)
        })
    }
}

/// A Profile's **Profile container** record (ADR-0086): its switch is on
/// while the record exists. While no Workspace is in it (`parked`), it holds
/// what its owner's record would.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileContainer {
    pub profile_id: String,
    pub docker_key: String,
    pub parked: bool,
    pub copy_skills: bool,
    pub copy_mcp: bool,
    pub firewall: Option<crate::container_firewall::Firewall>,
    pub ports: PortSettings,
    pub docker_context: Option<String>,
    pub docker_context_unknown: bool,
}

impl ProfileContainer {
    /// A new one, empty: switched on just now.
    pub fn new(profile_id: &str) -> Self {
        ProfileContainer {
            profile_id: profile_id.to_string(),
            docker_key: uuid::Uuid::new_v4().to_string(),
            parked: true,
            copy_skills: true,
            copy_mcp: true,
            firewall: None,
            // As for any Workspace switched to a container: Ask me.
            ports: PortSettings { policy: PortPolicy::Ask, ..Default::default() },
            docker_context: None,
            docker_context_unknown: false,
        }
    }
}

const PC_COLUMNS: &str =
    "profile_id, docker_key, parked, copy_skills, copy_mcp, firewall, ports, docker_context, docker_context_unknown";

fn read_pc(row: &rusqlite::Row) -> rusqlite::Result<ProfileContainer> {
    Ok(ProfileContainer {
        profile_id: row.get(0)?,
        docker_key: row.get(1)?,
        parked: row.get::<_, i64>(2)? != 0,
        copy_skills: row.get::<_, i64>(3)? != 0,
        copy_mcp: row.get::<_, i64>(4)? != 0,
        firewall: row.get::<_, Option<String>>(5)?.and_then(|t| serde_json::from_str(&t).ok()),
        ports: row.get::<_, Option<String>>(6)?.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default(),
        docker_context: row.get(7)?,
        docker_context_unknown: row.get::<_, i64>(8)? != 0,
    })
}

impl WorkspaceStore {
    /// A Profile's **Profile container** record; `None`: its switch is off.
    pub fn profile_container(&self, profile_id: &str) -> Result<Option<ProfileContainer>, AbundioError> {
        with_conn(self, |conn| {
            conn.query_row(
                &format!("SELECT {PC_COLUMNS} FROM profile_containers WHERE profile_id = ?1"),
                [profile_id],
                read_pc,
            )
            .optional()
        })
    }

    /// The Profile container whose Docker names come from `key`, if any.
    pub fn profile_container_by_key(&self, key: &str) -> Result<Option<ProfileContainer>, AbundioError> {
        with_conn(self, |conn| {
            conn.query_row(
                &format!("SELECT {PC_COLUMNS} FROM profile_containers WHERE docker_key = ?1"),
                [key],
                read_pc,
            )
            .optional()
        })
    }

    /// Write a Profile container record (made if missing).
    /// Make `pc`'s record unless its Profile has one already: two switches
    /// turned on at once keep the first record and its key.
    pub fn create_profile_container(&self, pc: &ProfileContainer) -> Result<(), AbundioError> {
        let ports = serde_json::to_string(&pc.ports).expect("serialisable");
        with_conn(self, |conn| {
            conn.execute(
                "INSERT INTO profile_containers (profile_id, docker_key, parked, copy_skills, copy_mcp, ports)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(profile_id) DO NOTHING",
                rusqlite::params![
                    pc.profile_id,
                    pc.docker_key,
                    pc.parked as i64,
                    pc.copy_skills as i64,
                    pc.copy_mcp as i64,
                    ports,
                ],
            )?;
            Ok(())
        })
    }

    /// Save a Profile container's settings. Its key never changes while its
    /// record exists, so it is not written here.
    pub fn put_profile_container(&self, pc: &ProfileContainer) -> Result<(), AbundioError> {
        let firewall = pc.firewall.as_ref().map(|f| serde_json::to_string(f).expect("serialisable"));
        let ports = serde_json::to_string(&pc.ports).expect("serialisable");
        with_conn(self, |conn| {
            conn.execute(
                "INSERT INTO profile_containers (profile_id, docker_key, parked, copy_skills, copy_mcp, firewall, ports, docker_context, docker_context_unknown)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(profile_id) DO UPDATE SET
                   parked = excluded.parked, copy_skills = excluded.copy_skills,
                   copy_mcp = excluded.copy_mcp, firewall = excluded.firewall, ports = excluded.ports,
                   docker_context = excluded.docker_context, docker_context_unknown = excluded.docker_context_unknown",
                rusqlite::params![
                    pc.profile_id,
                    pc.docker_key,
                    pc.parked as i64,
                    pc.copy_skills as i64,
                    pc.copy_mcp as i64,
                    firewall,
                    ports,
                    pc.docker_context,
                    pc.docker_context_unknown as i64,
                ],
            )?;
            Ok(())
        })
    }

    /// Switch a Profile's Profile container off (its record goes).
    pub fn delete_profile_container(&self, profile_id: &str) -> Result<(), AbundioError> {
        with_conn(self, |conn| {
            conn.execute("DELETE FROM profile_containers WHERE profile_id = ?1", [profile_id])?;
            Ok(())
        })
    }

    /// A Workspace's Profile and kind: `(profile_id, is_orchestrator)`.
    pub fn workspace_profile(&self, workspace_id: &str) -> Result<Option<(String, bool)>, AbundioError> {
        with_conn(self, |conn| {
            conn.query_row(
                "SELECT profile_id, kind = 'orchestrator' FROM workspaces WHERE id = ?1",
                [workspace_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
            )
            .optional()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (WorkspaceStore, String) {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        let store = WorkspaceStore::new(conn);
        let ws = store.create("w", "/tmp/w", "00000000-0000-0000-0000-000000000001").unwrap();
        (store, ws.workspace.id)
    }

    #[test]
    fn a_workspace_without_a_row_is_not_a_container_workspace() {
        let (store, id) = store();
        assert_eq!(store.container_row(&id).unwrap(), None);
        assert!(!store.container_enabled(&id).unwrap());
    }

    #[test]
    fn a_row_round_trips_and_updates_in_place() {
        let (store, id) = store();
        let mut row = ContainerRow { workspace_id: id.clone(), enabled: true, ..Default::default() };
        store.put_container_row(&row).unwrap();
        assert!(store.container_enabled(&id).unwrap());
        row.source = Some(Source::Project);
        row.container = Some("abundio-abc".into());
        row.image = Some("abundio-ws-abc:latest".into());
        row.copy_skills = false;
        row.copy_mcp = false;
        row.made_by = Some("maker".into());
        store.put_container_row(&row).unwrap();
        assert_eq!(store.container_row(&id).unwrap(), Some(row));
        assert_eq!(store.container_rows().unwrap().len(), 1);
        assert_eq!(store.containers_made_by("maker").unwrap(), vec![id]);
    }

    #[test]
    fn the_row_goes_with_its_workspace() {
        let (store, id) = store();
        store.put_container_row(&ContainerRow { workspace_id: id.clone(), enabled: true, ..Default::default() }).unwrap();
        store.delete(&id).unwrap();
        assert_eq!(store.container_row(&id).unwrap(), None);
    }
    #[test]
    fn a_profile_container_round_trips_and_keeps_its_key_in_use() {
        let (store, _) = store();
        let profile = "00000000-0000-0000-0000-000000000001";
        assert_eq!(store.profile_container(profile).unwrap(), None);
        let mut pc = ProfileContainer::new(profile);
        store.put_profile_container(&pc).unwrap();
        assert_eq!(store.profile_container(profile).unwrap(), Some(pc.clone()));
        assert!(store.container_key_in_use(&pc.docker_key).unwrap());
        pc.parked = false;
        pc.docker_context = Some("colima".into());
        store.put_profile_container(&pc).unwrap();
        assert_eq!(store.profile_container_by_key(&pc.docker_key).unwrap(), Some(pc.clone()));
        store.delete_profile_container(profile).unwrap();
        assert_eq!(store.profile_container(profile).unwrap(), None);
        assert!(!store.container_key_in_use(&pc.docker_key).unwrap());
    }

    #[test]
    fn a_profile_containers_key_never_changes_once_made() {
        let (store, _) = store();
        let profile = "00000000-0000-0000-0000-000000000001";
        let first = ProfileContainer::new(profile);
        store.create_profile_container(&first).unwrap();
        // A second switch turned on at the same moment, with its own key.
        let mut second = ProfileContainer::new(profile);
        second.parked = false;
        store.create_profile_container(&second).unwrap();
        assert_eq!(store.profile_container(profile).unwrap(), Some(first.clone()));
        // Saving settings never swaps the key either.
        store.put_profile_container(&second).unwrap();
        assert_eq!(store.profile_container(profile).unwrap().unwrap().docker_key, first.docker_key);
    }
}
