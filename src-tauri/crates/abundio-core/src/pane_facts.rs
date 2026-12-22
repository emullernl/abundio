//! What Agent control says of a pane besides its status and layout: its
//! terminal title, live folder, running command, detected Agent, Progress
//! line, and whether shell integration reported in. Read from the pane's PTY
//! (`PtyManager::pty_facts`), with or without a Window (ADR-0100).

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneFacts {
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub command: Option<String>,
    pub detected_agent_id: Option<String>,
    pub progress: Option<String>,
    pub shell_integration_seen: bool,
    /// The **Handle prefix** of the pane's Agent ("Claude"), for a Default
    /// handle given here. Checked again by `agent_names::handle_prefix`.
    pub handle_prefix: Option<String>,
}
