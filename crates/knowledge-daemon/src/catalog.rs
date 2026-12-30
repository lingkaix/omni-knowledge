//! MCP tool names taken from the frozen command enum.
//!
//! Owner-only names are omitted from the catalog. That is the published MCP
//! surface, not a decision that the caller is the owner and not a second schema.

use omni_service::Command;

/// Every frozen command name, in enum order.
pub const COMMANDS: &[&str] = &[
    "library_list",
    "library_open",
    "library_create",
    "library_clone",
    "library_status",
    "mount_attach",
    "mount_detach",
    "mount_list",
    "browse",
    "source_details",
    "verify_source",
    "read_range",
    "read_representation",
    "annotate",
    "edit_text",
    "import_file",
    "transfer",
    "trash",
    "hydrate",
    "refresh",
    "pin",
    "process",
    "query",
    "job_status",
    "cancel",
    "operation_status",
    "history_list",
    "history_diff",
    "proposal_list",
    "proposal_diff",
    "confirm_merge",
    "sync",
    "sync_schedule",
    "epub_plan",
    "epub_export",
    "snapshot_plan",
    "snapshot_create",
    "package_inspect",
    "open_frozen",
    "restore_plan",
    "restore_apply",
    "migration_plan",
    "migration_apply",
    "v1_import_plan",
    "v1_export_plan",
    "exposure_get",
    "exposure_set",
];

/// Names the service owner keeps out of the MCP catalog, including in read-write mode.
pub const MCP_EXCLUDED: &[&str] = &[
    "library_open",
    "library_create",
    "library_clone",
    "mount_attach",
    "mount_detach",
    "trash",
    "hydrate",
    "confirm_merge",
    "sync",
    "sync_schedule",
    "epub_plan",
    "epub_export",
    "snapshot_plan",
    "snapshot_create",
    "package_inspect",
    "open_frozen",
    "restore_plan",
    "restore_apply",
    "migration_plan",
    "migration_apply",
    "v1_import_plan",
    "v1_export_plan",
    "exposure_get",
    "exposure_set",
];

/// Return the codec's `op` string for this command.
pub fn command_op(command: &Command) -> &'static str {
    match command {
        Command::LibraryList { .. } => "library_list",
        Command::LibraryOpen { .. } => "library_open",
        Command::LibraryCreate { .. } => "library_create",
        Command::LibraryClone { .. } => "library_clone",
        Command::LibraryStatus { .. } => "library_status",
        Command::MountAttach { .. } => "mount_attach",
        Command::MountDetach { .. } => "mount_detach",
        Command::MountList { .. } => "mount_list",
        Command::Browse { .. } => "browse",
        Command::SourceDetails { .. } => "source_details",
        Command::VerifySource { .. } => "verify_source",
        Command::ReadRange { .. } => "read_range",
        Command::ReadRepresentation { .. } => "read_representation",
        Command::Annotate { .. } => "annotate",
        Command::EditText { .. } => "edit_text",
        Command::ImportFile { .. } => "import_file",
        Command::Transfer { .. } => "transfer",
        Command::Trash { .. } => "trash",
        Command::Hydrate { .. } => "hydrate",
        Command::Refresh { .. } => "refresh",
        Command::Pin { .. } => "pin",
        Command::Process { .. } => "process",
        Command::Query { .. } => "query",
        Command::JobStatus { .. } => "job_status",
        Command::Cancel { .. } => "cancel",
        Command::OperationStatus { .. } => "operation_status",
        Command::HistoryList { .. } => "history_list",
        Command::HistoryDiff { .. } => "history_diff",
        Command::ProposalList { .. } => "proposal_list",
        Command::ProposalDiff { .. } => "proposal_diff",
        Command::ConfirmMerge { .. } => "confirm_merge",
        Command::Sync { .. } => "sync",
        Command::SyncSchedule { .. } => "sync_schedule",
        Command::EpubPlan { .. } => "epub_plan",
        Command::EpubExport { .. } => "epub_export",
        Command::SnapshotPlan { .. } => "snapshot_plan",
        Command::SnapshotCreate { .. } => "snapshot_create",
        Command::PackageInspect { .. } => "package_inspect",
        Command::OpenFrozen { .. } => "open_frozen",
        Command::RestorePlan { .. } => "restore_plan",
        Command::RestoreApply { .. } => "restore_apply",
        Command::MigrationPlan { .. } => "migration_plan",
        Command::MigrationApply { .. } => "migration_apply",
        Command::V1ImportPlan { .. } => "v1_import_plan",
        Command::V1ExportPlan { .. } => "v1_export_plan",
        Command::ExposureGet { .. } => "exposure_get",
        Command::ExposureSet { .. } => "exposure_set",
    }
}

/// Whether this op is listed by MCP `tools/list`.
pub fn mcp_visible(op: &str) -> bool {
    COMMANDS.contains(&op) && !MCP_EXCLUDED.contains(&op)
}

/// Tool names in catalog order.
pub fn mcp_tool_names() -> impl Iterator<Item = &'static str> {
    COMMANDS.iter().copied().filter(|op| mcp_visible(op))
}

/// Tools of the direct owner-launched stdio face, including the frozen service projection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StdioTool {
    /// A published frozen wire command with the existing transport and policy checks.
    Wire(&'static str),
    /// Governed notebook retrieval.
    KnowledgeRetrieval,
    /// List published notebook pages through the notebook owner.
    NotebookList,
    /// Read an active page at the current or a proven accepted revision.
    NotebookRead,
    /// Select guidance for a task from one accepted notebook revision.
    Rules,
    /// Retain the fixed draft name without granting proposal authority.
    ProposalDraft,
    /// List installed skills admitted by the selected workspace schema.
    SkillList,
    /// Read one exact file from a digest-identified Skill.
    SkillContentRead,
    /// Request native human approval to register one captured summary.
    SourceRegister,
}

impl StdioTool {
    /// Returns the published name used by both direct stdio discovery and dispatch.
    pub fn name(self) -> &'static str {
        match self {
            Self::Wire(op) => op,
            Self::KnowledgeRetrieval => "knowledge_retrieval",
            Self::NotebookList => "knowledge_notebook-list",
            Self::NotebookRead => "knowledge_notebook-read",
            Self::Rules => "knowledge_rules",
            Self::ProposalDraft => "knowledge_proposal-draft",
            Self::SkillList => "catalog_skill-list",
            Self::SkillContentRead => "catalog_skill-content-read",
            Self::SourceRegister => "knowledge_source-register",
        }
    }

    /// Gives the direct stdio argument schema for discovery.
    pub fn input_schema(self) -> serde_json::Value {
        use serde_json::json;
        let fields: &[&str] = match self {
            Self::KnowledgeRetrieval => {
                return json!({
                    "type":"object", "additionalProperties":false, "required":["query"],
                    "properties":{"query":{
                        "type":"object", "additionalProperties":false,
                        "required":["library_ids","keywords","methods","required_tags","case_sensitive","limit","budget","image_query"],
                        "properties":{
                            "library_ids":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":1},
                            "keywords":{"type":"array","items":{"type":"string"}},
                            "methods":{"type":"array","items":{"enum":["bm25","literal","regex","files","tags","semantic"]}},
                            "required_tags":{"type":"array","items":{"type":"string"}},
                            "case_sensitive":{"type":"boolean"},"limit":{"type":"integer","minimum":1,"maximum":10000},
                            "include_sources":{"const":false},"include_inactive":{"const":false},"image_query":{"type":"null"},
                            "budget":{"type":"object","additionalProperties":false,
                                "required":["max_files","max_bytes","max_millis","max_memory_bytes"],
                                "properties":{"max_files":{"type":"integer"},"max_bytes":{"type":"string"},
                                    "max_millis":{"type":"integer"},"max_memory_bytes":{"type":"string"}}}
                        }
                    }}
                });
            }
            Self::NotebookList => &["library_id"],
            Self::NotebookRead => {
                return json!({
                    "type":"object","required":["library_id","page_id"],"additionalProperties":false,
                    "properties":{"library_id":{"type":"string"},"page_id":{"type":"string"},"revision":{"type":"string"}}
                });
            }
            Self::Rules => {
                return json!({
                    "type":"object","required":["library_id","paths","role","type","phase"],"additionalProperties":false,
                    "properties":{"library_id":{"type":"string"},"paths":{"type":"array","minItems":1,"items":{"type":"string"}},
                        "role":{"type":"string","minLength":1},"type":{"type":"string","minLength":1},
                        "phase":{"enum":["derive","apply"]},"budget_bytes":{"type":"integer","minimum":0,"default":4096}}
                });
            }
            Self::SkillList => &[],
            Self::SkillContentRead => &["skillId", "digest", "path"],
            Self::SourceRegister => &["libraryId", "title", "content"],
            _ => return json!({ "type": "object" }),
        };
        let properties: serde_json::Map<_, _> = fields
            .iter()
            .map(|field| (field.to_string(), json!({ "type": "string" })))
            .collect();
        json!({
            "type":"object", "properties":properties, "required":fields, "additionalProperties":false
        })
    }

    /// Describes the intended effect for introspection on the direct stdio face.
    pub fn description(self) -> &'static str {
        match self {
            Self::Wire(_) => "Frozen native service command fields excluding op",
            Self::KnowledgeRetrieval => "Search the eligible pages of the accepted notebook",
            Self::NotebookList => "List pages of the accepted notebook through its native owner",
            Self::NotebookRead => {
                "Read an active page by logical ID and optional accepted revision"
            }
            Self::Rules => {
                "Read applicable Rules and Lessons; derive excludes exemplars, apply includes them"
            }
            Self::ProposalDraft => {
                "Drafting is unavailable on direct stdio. With authorization use omni propose."
            }
            Self::SkillList => "List locally installed Skills allowed by the selected library",
            Self::SkillContentRead => "Read exact local Skill content by its tree digest",
            Self::SourceRegister => "Ask the local owner to register a captured summary under raw/",
        }
    }
}

/// Returns the direct stdio catalog in discovery order.
pub fn stdio_tools() -> impl Iterator<Item = StdioTool> {
    [
        StdioTool::KnowledgeRetrieval,
        StdioTool::NotebookList,
        StdioTool::NotebookRead,
        StdioTool::Rules,
        StdioTool::ProposalDraft,
        StdioTool::SkillList,
        StdioTool::SkillContentRead,
        StdioTool::SourceRegister,
    ]
    .into_iter()
    .chain(mcp_tool_names().map(StdioTool::Wire))
}

#[cfg(test)]
mod tests {
    use super::{COMMANDS, MCP_EXCLUDED, command_op, mcp_tool_names, mcp_visible};
    use omni_service::{Command, decode_request};

    #[test]
    fn catalog_matches_the_frozen_command_names() {
        assert_eq!(COMMANDS.len(), 47);
        assert_eq!(mcp_tool_names().count(), 47 - MCP_EXCLUDED.len());
        assert!(mcp_visible("library_list"));
        assert!(!mcp_visible("exposure_set"));
        assert!(!mcp_visible("library_open"));
        let request = decode_request(
            br#"{"wire_version":1,"request_id":"catalog","command":{"op":"library_list"}}"#,
        )
        .unwrap();
        assert!(matches!(request.command, Command::LibraryList { .. }));
        assert_eq!(command_op(&request.command), "library_list");
        for name in COMMANDS {
            assert!(mcp_visible(name) ^ MCP_EXCLUDED.contains(name), "{name}");
        }
    }
}
