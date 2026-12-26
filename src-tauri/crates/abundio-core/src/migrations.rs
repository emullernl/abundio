use rusqlite::Connection;
use std::path::Path;
use std::sync::OnceLock;

pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
    ("002_add_tabs", include_str!("../migrations/002_add_tabs.sql")),
    (
        "003_add_session_position",
        include_str!("../migrations/003_add_session_position.sql"),
    ),
    (
        "004_add_file_tabs",
        include_str!("../migrations/004_add_file_tabs.sql"),
    ),
    (
        "005_add_base_branch",
        include_str!("../migrations/005_add_base_branch.sql"),
    ),
    (
        "006_rename_sessions_to_workspaces",
        include_str!("../migrations/006_rename_sessions_to_workspaces.sql"),
    ),
    (
        "007_add_last_branch",
        include_str!("../migrations/007_add_last_branch.sql"),
    ),
    (
        "008_add_profiles",
        include_str!("../migrations/008_add_profiles.sql"),
    ),
    (
        "009_recover_lost_tabs",
        include_str!("../migrations/009_recover_lost_tabs.sql"),
    ),
    ("010_add_notes", include_str!("../migrations/010_add_notes.sql")),
    (
        "011_add_worktree_setup_commands",
        include_str!("../migrations/011_add_worktree_setup_commands.sql"),
    ),
    (
        "012_add_agent_turns",
        include_str!("../migrations/012_add_agent_turns.sql"),
    ),
    (
        "013_add_workspace_env_vars",
        include_str!("../migrations/013_add_workspace_env_vars.sql"),
    ),
    (
        "014_add_env_injection_disabled",
        include_str!("../migrations/014_add_env_injection_disabled.sql"),
    ),
    (
        "015_add_prompt_actions",
        include_str!("../migrations/015_add_prompt_actions.sql"),
    ),
    (
        "016_add_markdown_windows",
        include_str!("../migrations/016_add_markdown_windows.sql"),
    ),
    (
        "017_markdown_windows_canonical_key",
        include_str!("../migrations/017_markdown_windows_canonical_key.sql"),
    ),
    (
        "018_file_windows",
        include_str!("../migrations/018_file_windows.sql"),
    ),
    (
        "019_file_window_placement",
        include_str!("../migrations/019_file_window_placement.sql"),
    ),
    (
        "020_workspace_restore",
        include_str!("../migrations/020_workspace_restore.sql"),
    ),
    (
        "021_pane_numbers",
        include_str!("../migrations/021_pane_numbers.sql"),
    ),
    (
        "022_tab_ownership",
        include_str!("../migrations/022_tab_ownership.sql"),
    ),
    (
        "023_orchestrator",
        include_str!("../migrations/023_orchestrator.sql"),
    ),
    (
        "024_orchestrator_tab_view",
        include_str!("../migrations/024_orchestrator_tab_view.sql"),
    ),
    (
        "025_joined_profiles",
        include_str!("../migrations/025_joined_profiles.sql"),
    ),
    (
        "026_pdf_position",
        include_str!("../migrations/026_pdf_position.sql"),
    ),
    (
        "027_workspace_containers",
        include_str!("../migrations/027_workspace_containers.sql"),
    ),
    (
        "028_container_copy_skills",
        include_str!("../migrations/028_container_copy_skills.sql"),
    ),
    (
        "029_container_copy_mcp",
        include_str!("../migrations/029_container_copy_mcp.sql"),
    ),
    (
        "030_container_writable_dirs",
        include_str!("../migrations/030_container_writable_dirs.sql"),
    ),
    (
        "031_container_firewall_and_ports",
        include_str!("../migrations/031_container_firewall_and_ports.sql"),
    ),
    ("032_shared_containers", include_str!("../migrations/032_shared_containers.sql")),
    ("033_container_context", include_str!("../migrations/033_container_context.sql")),
    ("034_profile_containers", include_str!("../migrations/034_profile_containers.sql")),
    ("035_turn_tokens", include_str!("../migrations/035_turn_tokens.sql")),
    ("036_worktree_origin", include_str!("../migrations/036_worktree_origin.sql")),
    ("037_note_revision", include_str!("../migrations/037_note_revision.sql")),
    ("038_interrupted_agents", include_str!("../migrations/038_interrupted_agents.sql")),
    ("039_repeating_tasks", include_str!("../migrations/039_repeating_tasks.sql")),
    ("040_nothing_to_do_runs", include_str!("../migrations/040_nothing_to_do_runs.sql")),
    ("041_repeating_task_origin", include_str!("../migrations/041_repeating_task_origin.sql")),
];

pub fn run_migrations(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _migrations (
            name TEXT PRIMARY KEY,
            applied_at INTEGER NOT NULL DEFAULT (unixepoch())
        )",
    )?;

    for (name, sql) in MIGRATIONS {
        let already_applied: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM _migrations WHERE name = ?1)",
            [name],
            |row| row.get(0),
        )?;

        if !already_applied {
            apply_one(conn, name, sql)?;
            log::info!("Applied migration: {}", name);
        }
    }

    Ok(())
}

/// Applies a single migration atomically: the migration SQL and the
/// bookkeeping `_migrations` row commit together, or both roll back.
///
/// **PRAGMA foreign_keys handling.** SQLite documents that `PRAGMA
/// foreign_keys` is a no-op inside an open transaction. The naive approach —
/// putting `PRAGMA foreign_keys = OFF` at the start of a migration SQL and
/// `ON` at the end — silently fails to take effect once we wrap the migration
/// in a SAVEPOINT, which means cascade-delete FKs (like `tabs.workspace_id
/// ON DELETE CASCADE`) fire during table-rebuild migrations and silently
/// destroy data. To avoid this, we extract leading and trailing PRAGMA
/// `foreign_keys` statements from the migration SQL and execute them outside
/// the SAVEPOINT. The schema-changing part of the migration runs inside.
fn apply_one(conn: &Connection, name: &str, sql: &str) -> Result<(), rusqlite::Error> {
    let (prefix_pragmas, body, suffix_pragmas) = split_fk_pragmas(sql);

    if !prefix_pragmas.is_empty() {
        conn.execute_batch(&prefix_pragmas)?;
    }

    conn.execute_batch("SAVEPOINT migration;")?;

    let result: Result<(), rusqlite::Error> = (|| {
        conn.execute_batch(&body)?;
        conn.execute("INSERT INTO _migrations (name) VALUES (?1)", [name])?;
        Ok(())
    })();

    if result.is_err() {
        conn.execute_batch("ROLLBACK TO migration; RELEASE migration;")
            .ok();
        // Restore default FK enforcement on failure too — otherwise a failed
        // migration that ran the prefix PRAGMA would leave FK enforcement off
        // for the rest of the app lifetime.
        let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
        return result;
    }

    conn.execute_batch("RELEASE migration;")?;

    if !suffix_pragmas.is_empty() {
        conn.execute_batch(&suffix_pragmas)?;
    }

    Ok(())
}

/// Splits a migration SQL string into three parts: leading `PRAGMA
/// foreign_keys = ...` statements, the body (everything else), and trailing
/// `PRAGMA foreign_keys = ...` statements. A statement is considered a
/// foreign-keys PRAGMA only if its first non-whitespace, non-comment token
/// matches case-insensitively. Comments and blank lines bookending the SQL
/// are kept with the body.
fn split_fk_pragmas(sql: &str) -> (String, String, String) {
    // Split on `;` to get rough statements. SQLite allows multiline statements
    // and we don't need a full parser — migrations don't include semicolons
    // inside string literals (we control the SQL).
    let raw: Vec<&str> = sql.split(';').collect();

    let is_fk_pragma = |stmt: &str| {
        let trimmed = stmt
            .lines()
            .filter(|line| !line.trim_start().starts_with("--"))
            .collect::<Vec<_>>()
            .join(" ")
            .trim()
            .to_lowercase();
        trimmed.starts_with("pragma foreign_keys")
    };

    // Find the index of the first non-FK-PRAGMA statement (start of body) and
    // the index after the last non-FK-PRAGMA statement (end of body).
    let mut body_start = 0usize;
    while body_start < raw.len() && raw[body_start].trim().is_empty() {
        body_start += 1;
    }
    while body_start < raw.len() && is_fk_pragma(raw[body_start]) {
        body_start += 1;
    }
    let mut body_end = raw.len();
    while body_end > body_start && raw[body_end - 1].trim().is_empty() {
        body_end -= 1;
    }
    while body_end > body_start && is_fk_pragma(raw[body_end - 1]) {
        body_end -= 1;
    }

    let join_with_semicolons = |parts: &[&str]| -> String {
        let mut out = String::new();
        for p in parts {
            let trimmed = p.trim();
            if trimmed.is_empty() {
                continue;
            }
            out.push_str(trimmed);
            out.push_str(";\n");
        }
        out
    };

    let prefix = join_with_semicolons(&raw[..body_start]);
    let body = raw[body_start..body_end].join(";");
    let suffix = join_with_semicolons(&raw[body_end..]);

    (prefix, body, suffix)
}

/// Whether this process started with no database on disk — i.e. a genuinely
/// new install, as opposed to an upgrade.
///
/// Sampled inside [`open_db`], *after* the previous-epoch import and *before*
/// `Connection::open` creates the file. That ordering is the whole answer: a
/// returning user's database is already in place by the time we look (either it
/// was never moved, or `import_legacy_state_if_needed` has just copied it
/// there — see ADR-0025), so absence at that instant means nobody has ever run
/// this app.
///
/// Memoised, because `open_db` is called more than once during startup and
/// every call after the first would see the file the first one created.
static DB_WAS_ABSENT_AT_STARTUP: OnceLock<bool> = OnceLock::new();

/// The sampling itself, pure and takeable against a temp dir. [`open_db`] keeps
/// only the `OnceLock::set`, so the interesting half is testable without the
/// process-global memoisation — which a test could set exactly once, poisoning
/// every other test in the binary.
fn sample_db_absence(db_path: &Path) -> bool {
    !db_path.exists()
}

/// See [`DB_WAS_ABSENT_AT_STARTUP`].
///
/// Callers must run after the first [`open_db`]. Before that there is no answer,
/// and the `false` returned here is read by its caller as "this is an existing
/// install" — which silently disables **Agent seeding** for every new install
/// (ADR-0037). The `debug_assert` turns that into a test failure rather than a
/// shipped bug with no symptom but a toggle set nobody asked for.
pub fn db_was_absent_at_startup() -> bool {
    debug_assert!(
        DB_WAS_ABSENT_AT_STARTUP.get().is_some(),
        "db_was_absent_at_startup called before the first open_db"
    );
    *DB_WAS_ABSENT_AT_STARTUP.get().unwrap_or(&false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        conn
    }

    // ── Fresh-install sampling (ADR-0037) ──

    /// The whole point: a path with nothing at it means nobody has ever run
    /// this app. `open_db` samples this before `Connection::open` creates the
    /// file, so it is the one moment the answer is still available.
    #[test]
    fn sample_db_absence_is_true_when_the_file_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert!(super::sample_db_absence(&dir.path().join("abundio.db")));
    }

    #[test]
    fn sample_db_absence_is_false_once_the_file_exists() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("abundio.db");
        std::fs::write(&db, b"").unwrap();
        assert!(!super::sample_db_absence(&db));
    }

    /// An empty file still counts as present — the upgrade path must not treat
    /// a database `Connection::open` created a moment ago as a new install.
    #[test]
    fn sample_db_absence_does_not_care_about_the_file_contents() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("abundio.db");
        std::fs::write(&db, b"not a database").unwrap();
        assert!(!super::sample_db_absence(&db));
    }

    #[test]
    fn run_migrations_succeeds() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
    }

    #[test]
    fn run_migrations_is_idempotent() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();
    }

    #[test]
    fn workspaces_table_exists() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
        let count: i32 = conn
            .query_row("SELECT COUNT(*) FROM workspaces", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn tabs_table_exists() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
        let count: i32 = conn
            .query_row("SELECT COUNT(*) FROM tabs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn migrations_table_has_entries() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
        let count: i32 = conn
            .query_row("SELECT COUNT(*) FROM _migrations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, MIGRATIONS.len() as i32);
    }

    #[test]
    fn env_bundle_and_var_tables_exist() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
        for table in ["workspace_env_bundles", "workspace_env_vars"] {
            let count: i32 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 0, "{table} should exist and be empty");
        }
    }

    #[test]
    fn workspaces_has_no_env_json_column() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
        let mut stmt = conn.prepare("PRAGMA table_info(workspaces)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .map(|c| c.unwrap())
            .collect();
        assert!(
            !cols.iter().any(|c| c == "env_json"),
            "013 should have dropped env_json, got {cols:?}"
        );
    }

    /// Only one Bundle per Workspace may be injected. The partial unique index
    /// is what enforces it — without it, two injected Bundles would silently
    /// both land in a spawned PTY's environment.
    #[test]
    fn only_one_injected_bundle_per_workspace() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
        seed_workspace(&conn, "ws-1");

        conn.execute(
            "INSERT INTO workspace_env_bundles (id, workspace_id, name, injected) VALUES ('b1', 'ws-1', 'default', 1)",
            [],
        )
        .unwrap();
        let second = conn.execute(
            "INSERT INTO workspace_env_bundles (id, workspace_id, name, injected) VALUES ('b2', 'ws-1', 'production', 1)",
            [],
        );
        assert!(second.is_err(), "a second injected bundle must be rejected");

        // Non-injected siblings are fine, and so is an injected bundle in a
        // different Workspace.
        conn.execute(
            "INSERT INTO workspace_env_bundles (id, workspace_id, name, injected) VALUES ('b3', 'ws-1', 'production', 0)",
            [],
        )
        .unwrap();
    }

    /// Deleting a Workspace must cascade two levels: bundles, then their vars.
    #[test]
    fn env_vars_cascade_two_levels_on_workspace_delete() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        seed_workspace(&conn, "ws-1");

        conn.execute(
            "INSERT INTO workspace_env_bundles (id, workspace_id, name, injected) VALUES ('b1', 'ws-1', 'default', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO workspace_env_vars (id, bundle_id, name, nonce, ciphertext) VALUES ('v1', 'b1', 'TOKEN', X'00', X'00')",
            [],
        )
        .unwrap();

        conn.execute("DELETE FROM workspaces WHERE id = 'ws-1'", [])
            .unwrap();

        let bundles: i32 = conn
            .query_row("SELECT COUNT(*) FROM workspace_env_bundles", [], |r| r.get(0))
            .unwrap();
        let vars: i32 = conn
            .query_row("SELECT COUNT(*) FROM workspace_env_vars", [], |r| r.get(0))
            .unwrap();
        assert_eq!(bundles, 0, "bundles should cascade from workspaces");
        assert_eq!(vars, 0, "vars should cascade from bundles");
    }

    fn seed_workspace(conn: &Connection, id: &str) {
        conn.execute(
            "INSERT INTO workspaces (id, name, root_folder, position, profile_id)
             VALUES (?1, 'W', '/tmp', 0, '00000000-0000-0000-0000-000000000001')",
            [id],
        )
        .unwrap();
    }

    /// Simulates the wedged state of users who ran the original buggy 008:
    /// their workspaces exist but every tab was cascade-deleted. After all
    /// migrations apply, every workspace must have at least one tab again.
    #[test]
    fn migration_009_backfills_default_tab_for_tabless_workspaces() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
        // Simulate the wedged state: profile exists, workspace exists, no
        // tabs. (Real users got here via the FK cascade; we just delete the
        // tabs directly for the test.)
        conn.execute(
            "INSERT INTO workspaces (id, name, root_folder) VALUES ('w1', 'Survivor', '/tmp')",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM tabs WHERE workspace_id = 'w1'", [])
            .unwrap();
        // Pretend 009 hasn't run yet so we can re-apply it.
        conn.execute(
            "DELETE FROM _migrations WHERE name = '009_recover_lost_tabs'",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let tab_count: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM tabs WHERE workspace_id = 'w1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tab_count, 1, "Each tabless workspace gets exactly one tab");

        let layout: String = conn
            .query_row(
                "SELECT layout_json FROM tabs WHERE workspace_id = 'w1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        // The recovered layout must be valid JSON describing a terminal pane
        // with a non-"default" pane id.
        assert!(layout.contains("\"type\":\"terminal\""));
        assert!(!layout.contains("\"id\":\"default\""));
    }

    #[test]
    fn profiles_table_exists_with_default() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
        let count: i32 = conn
            .query_row("SELECT COUNT(*) FROM profiles", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let name: String = conn
            .query_row("SELECT name FROM profiles", [], |r| r.get(0))
            .unwrap();
        assert_eq!(name, "Default");
    }

    #[test]
    fn workspaces_have_profile_id_column() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
        // Inserting a workspace without specifying profile_id should use the default
        conn.execute(
            "INSERT INTO workspaces (id, name, root_folder) VALUES ('w1', 'Test', '/tmp')",
            [],
        )
        .unwrap();
        let profile_id: String = conn
            .query_row(
                "SELECT profile_id FROM workspaces WHERE id = 'w1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(profile_id, "00000000-0000-0000-0000-000000000001");
    }

    #[test]
    fn deleting_profile_cascades_to_workspaces() {
        let conn = test_db();
        run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO workspaces (id, name, root_folder) VALUES ('w1', 'Test', '/tmp')",
            [],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM profiles WHERE id = '00000000-0000-0000-0000-000000000001'",
            [],
        )
        .unwrap();
        let count: i32 = conn
            .query_row("SELECT COUNT(*) FROM workspaces", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    /// Simulates a DB wedged by an earlier broken 008 attempt: profiles table
    /// and Default row exist, but workspaces still has the pre-008 schema and
    /// 008 is not in _migrations. The current 008 must recover.
    #[test]
    fn migration_008_recovers_from_partial_previous_run() {
        let conn = test_db();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS _migrations (
                name TEXT PRIMARY KEY,
                applied_at INTEGER NOT NULL DEFAULT (unixepoch())
            )",
        )
        .unwrap();
        for (name, sql) in MIGRATIONS.iter().take(7) {
            conn.execute_batch(sql).unwrap();
            conn.execute("INSERT INTO _migrations (name) VALUES (?1)", [name])
                .unwrap();
        }
        // Insert a pre-existing workspace.
        conn.execute(
            "INSERT INTO workspaces (id, name, root_folder) VALUES ('w1', 'Pre', '/tmp/pre')",
            [],
        )
        .unwrap();
        // Simulate the partial state left by the previous broken 008:
        // profiles table + Default row created, but workspaces not rebuilt
        // and 008 not in _migrations.
        conn.execute_batch(
            "CREATE TABLE profiles (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                position INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL DEFAULT (unixepoch()),
                updated_at INTEGER NOT NULL DEFAULT (unixepoch())
            );
            INSERT INTO profiles (id, name, position) VALUES
                ('00000000-0000-0000-0000-000000000001', 'Default', 0);",
        )
        .unwrap();

        // Run all migrations — 008 should recover.
        run_migrations(&conn).unwrap();

        // workspaces row preserved with backfilled profile_id.
        let profile_id: String = conn
            .query_row(
                "SELECT profile_id FROM workspaces WHERE id = 'w1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(profile_id, "00000000-0000-0000-0000-000000000001");
        // Profiles table still has exactly one Default row.
        let count: i32 = conn
            .query_row("SELECT COUNT(*) FROM profiles", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        // 008 is now in _migrations.
        let applied: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM _migrations WHERE name = '008_add_profiles')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(applied);
    }

    /// Migration 040 makes the table of Runs anew: what is in it stays, and so
    /// do the rules of its indexes.
    #[test]
    fn runs_from_before_nothing_to_do_survive() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE _migrations (name TEXT PRIMARY KEY, applied_at INTEGER NOT NULL DEFAULT 0);").unwrap();
        for (name, sql) in MIGRATIONS.iter().take_while(|(name, _)| *name != "040_nothing_to_do_runs") {
            apply_one(&conn, name, sql).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO workspaces (id, name, root_folder, profile_id)
                 VALUES ('w', 'App', '/tmp/app', '00000000-0000-0000-0000-000000000001');
             INSERT INTO repeating_tasks (id, workspace_id, name, input, prompt, agent_id, schedule, state, created_at)
                 VALUES ('t', 'w', 'T', 'i', 'p', 'claude', '{}', 'active', 1);
             INSERT INTO repeating_task_runs
                 (id, task_id, state, started_at, ended_at, reason, final_text, pane_id, pty_id, opened_tab, report, process_id)
                 VALUES (4, 't', 'failed', 10, 20, 'why', 'text', 'pane', 'pty', 1, 'failed', 7),
                        (9, 't', 'running', 30, NULL, NULL, NULL, 'pane2', NULL, 0, NULL, 8);",
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        let rows: Vec<String> = conn
            .prepare(
                "SELECT json_array(id, task_id, state, started_at, ended_at, reason, final_text, pane_id, pty_id,
                     opened_tab, report, process_id, wait_seconds, times, first_started_at)
                 FROM repeating_task_runs ORDER BY id",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            [
                r#"[4,"t","failed",10,20,"why","text","pane","pty",1,"failed",7,null,1,null]"#,
                r#"[9,"t","running",30,null,null,null,"pane2",null,0,null,8,null,1,null]"#,
            ]
        );
        let add = |state: &str| {
            let sql = "INSERT INTO repeating_task_runs (task_id, state, started_at, process_id) VALUES ('t', ?1, 40, 1)";
            conn.execute(sql, [state])
        };
        assert!(add("running").is_err(), "one at a time");
        assert!(add("other").is_err());
        add("nothingToDo").unwrap();
        assert_eq!(conn.last_insert_rowid(), 10);
        let indexes: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name LIKE 'idx_repeating_task_runs_%'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(indexes, 2);
        conn.execute("DELETE FROM workspaces WHERE id = 'w'", []).unwrap();
        let left: i64 = conn.query_row("SELECT COUNT(*) FROM repeating_task_runs", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "they still go with their task");
    }

    /// Regression test for the bug where migration 008's PRAGMA foreign_keys
    /// = OFF was silently ignored inside the apply_one SAVEPOINT, causing
    /// DROP TABLE workspaces to cascade-delete every tab via the existing
    /// tabs.workspace_id ON DELETE CASCADE FK. After the fix, tabs survive
    /// the workspaces table rebuild.
    #[test]
    fn migration_008_preserves_tabs() {
        let conn = test_db();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS _migrations (
                name TEXT PRIMARY KEY,
                applied_at INTEGER NOT NULL DEFAULT (unixepoch())
            )",
        )
        .unwrap();
        for (name, sql) in MIGRATIONS.iter().take(7) {
            conn.execute_batch(sql).unwrap();
            conn.execute("INSERT INTO _migrations (name) VALUES (?1)", [name])
                .unwrap();
        }
        // Insert a workspace AND a tab under the pre-008 schema.
        conn.execute(
            "INSERT INTO workspaces (id, name, root_folder) VALUES ('w1', 'WS', '/tmp/ws')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tabs (id, workspace_id, name, layout_json, position) \
             VALUES ('t1', 'w1', 'Terminal 1', '{}', 0)",
            [],
        )
        .unwrap();

        // Now run all migrations — 008 must not cascade-delete the tab.
        run_migrations(&conn).unwrap();

        let tab_count: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM tabs WHERE workspace_id = 'w1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            tab_count, 1,
            "Migration 008 must preserve tabs across the workspaces table rebuild"
        );
    }

    /// Simulates an existing production DB at migration version 7 with rows
    /// already in workspaces, then runs the 008 migration and verifies the
    /// rows are preserved and assigned to the default profile. This is the
    /// scenario that exposed the original "Cannot add a REFERENCES column
    /// with non-NULL default value" bug.
    #[test]
    fn migration_008_backfills_existing_workspaces() {
        let conn = test_db();
        // Create the migrations bookkeeping table and run only migrations 1..=7
        // manually so 008 runs against a populated workspaces table — the
        // scenario that exposed the original FK/default bug.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS _migrations (
                name TEXT PRIMARY KEY,
                applied_at INTEGER NOT NULL DEFAULT (unixepoch())
            )",
        )
        .unwrap();
        for (name, sql) in MIGRATIONS.iter().take(7) {
            conn.execute_batch(sql).unwrap();
            conn.execute("INSERT INTO _migrations (name) VALUES (?1)", [name])
                .unwrap();
        }
        // Insert a workspace under the pre-profile schema.
        conn.execute(
            "INSERT INTO workspaces (id, name, root_folder) VALUES ('legacy', 'OldWS', '/tmp/legacy')",
            [],
        )
        .unwrap();

        // Now run all migrations (which will only run 008 since 1..=7 are marked applied).
        run_migrations(&conn).unwrap();

        let profile_id: String = conn
            .query_row(
                "SELECT profile_id FROM workspaces WHERE id = 'legacy'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(profile_id, "00000000-0000-0000-0000-000000000001");

        // Profile cascade still works on the post-migration table.
        conn.execute(
            "DELETE FROM profiles WHERE id = '00000000-0000-0000-0000-000000000001'",
            [],
        )
        .unwrap();
        let count: i32 = conn
            .query_row("SELECT COUNT(*) FROM workspaces", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}

pub fn open_db() -> Result<Connection, crate::db_open::DbOpenError> {
    use crate::db_open::{DbOpenError, DbOpenStage};

    // On first run of this data epoch, seed it from the previous version's
    // database (a copy, so older builds keep working — see app_paths.rs).
    // Once it has succeeded, later calls are no-ops; a failed import runs
    // again on the next call.
    let import_done = crate::app_paths::import_legacy_state_if_needed();

    let db_path = crate::app_paths::db_path();
    let fail = |stage: DbOpenStage, message: String| DbOpenError {
        stage,
        path: db_path.clone(),
        message,
    };

    // Sample before `Connection::open` below, which creates the file. See
    // DB_WAS_ABSENT_AT_STARTUP. Not while the import is still owed: the file
    // is absent then only because the copy failed, and a Try Again that
    // imports it would otherwise be taken for a new install.
    let absent = sample_db_absence(&db_path);
    if import_done {
        let _ = DB_WAS_ABSENT_AT_STARTUP.set(absent);
    }

    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| fail(DbOpenStage::Folder, e.to_string()))?;
    }

    // rusqlite already gives every connection a 5 s busy timeout, so short
    // locks (security software scanning the file) are waited out here.
    let conn = Connection::open(&db_path).map_err(|e| fail(DbOpenStage::Open, e.to_string()))?;

    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")
        .map_err(|e| fail(DbOpenStage::Open, e.to_string()))?;

    run_migrations(&conn).map_err(|e| fail(DbOpenStage::Migrate, e.to_string()))?;

    // The import failed but the database opened anyway (a fresh, empty one,
    // as before this retry existed): record the sample now, so it is set.
    let _ = DB_WAS_ABSENT_AT_STARTUP.set(absent);

    Ok(conn)
}
