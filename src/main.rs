//! Human and agent command-line entry point with structured output and explicit failures.
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use knowledge_daemon::UnboundHandler;
use omni_knowledge::{IndexOptions, KnowledgeBase, embedding, epub, extract};
use serde::Serialize;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Local knowledge-library command line; mutations never delete original files.
#[derive(Parser)]
#[command(
    name = "omni",
    version,
    about = "Local knowledge search for humans and agents"
)]
struct Arguments {
    /// Selected library or any folder inside it.
    #[arg(long, short, global = true, default_value = ".")]
    root: PathBuf,
    /// Emit structured JSON, including errors on stderr.
    #[arg(long, global = true)]
    json: bool,
    /// Operation to perform.
    #[command(subcommand)]
    command: Operation,
}

/// Explicit lifecycle, retrieval, and conversion operations.
#[derive(Subcommand)]
enum Operation {
    /// Initialize a folder with an agent guide, OKF concepts, and local model configuration.
    Init {
        /// Folder to initialize; defaults to --root.
        path: Option<PathBuf>,
        /// Library display name.
        #[arg(long, default_value = "My Knowledge")]
        name: String,
    },
    /// Copy sources into raw/ without overwriting and reconcile the lexical index.
    Add {
        /// Files to copy; originals remain intact.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Exact tags for each imported source.
        #[arg(long = "tag")]
        tags: Vec<String>,
    },
    /// Reconcile files and publish an atomic lexical or multimodal index.
    Index {
        /// Generate vectors using the configured local provider.
        #[arg(long)]
        embeddings: bool,
        /// Re-extract and re-embed unchanged files.
        #[arg(long)]
        force: bool,
        /// Reconcile all nested libraries independently.
        #[arg(long)]
        recursive: bool,
    },
    /// Preview, apply, or undo explicit source-tracking journal compaction.
    JournalCompact {
        /// Atomically replace the journal with the compacted stream, keeping the sized original.
        #[arg(long, conflicts_with = "undo")]
        apply: bool,
        /// Atomically restore the kept sized original journal backup.
        #[arg(long, conflicts_with = "apply")]
        undo: bool,
        /// Journal writer stream name to compact.
        #[arg(long, default_value = "native")]
        writer: String,
    },
    /// Check one authored Markdown file against the local OpenKit OKF profile.
    Validate {
        /// Library-relative path under pages/.
        path: String,
        /// Apply the project schema's requirements for new authorship.
        #[arg(long)]
        authoring: bool,
    },
    /// Bind a private external Git history and select the local curator interactively.
    HistoryBind {
        /// Fully qualified branch in the selected bare repository.
        #[arg(long)]
        baseline: String,
        /// Selected curator Git name.
        #[arg(long)]
        name: String,
        /// Selected curator Git email.
        #[arg(long)]
        email: String,
        /// Explicitly select unsigned local history.
        #[arg(long, required = true)]
        unsigned: bool,
    },
    /// Draft an isolated OKF page or scope schema without modifying the library.
    Propose {
        /// Stable operation ID for the draft.
        #[arg(long)]
        operation_id: String,
        /// ID for the isolated proposal branch.
        proposal_id: String,
        /// Exact accepted base commit.
        #[arg(long)]
        base: String,
        /// Library-relative page or schema path.
        path: String,
        /// File with the complete candidate bytes.
        #[arg(long)]
        file: PathBuf,
        /// Recorded agent attribution claim.
        #[arg(long, default_value = "local-cli")]
        agent: String,
    },
    /// List a bounded page of proposals from the selected local History.
    Proposals {
        /// Exclusive continuation ID from the preceding page.
        #[arg(long)]
        after: Option<String>,
        /// Maximum number of proposals to return.
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Read the complete, digest-bound patch of one proposal.
    ProposalDiff {
        /// Proposal ID from a draft or list result.
        proposal_id: String,
    },
    /// Interactively publish the exact tuple reviewed by the local curator.
    Publish {
        /// Stable integration operation ID for publication and any retry.
        #[arg(long)]
        operation_id: String,
        /// Reviewed proposal ID.
        proposal_id: String,
        /// Reviewed accepted base commit.
        #[arg(long)]
        base: String,
        /// Reviewed proposal candidate commit.
        #[arg(long)]
        candidate: String,
        /// SHA-256 of the complete reviewed patch.
        #[arg(long)]
        diff_digest: String,
    },
    /// Search local libraries with the pinned ripgrep.
    #[command(disable_help_flag = true, disable_version_flag = true)]
    Rg {
        /// Native ripgrep arguments.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// Retrieve source-linked evidence with exact optional tag filters.
    Search {
        /// Query text or grep regular expression.
        #[arg(default_value = "")]
        query: String,
        /// Lexical, grep, semantic, hybrid, or filename retrieval.
        #[arg(long, value_enum, default_value = "bm25")]
        mode: QueryMode,
        /// Required complete tag, ignoring case by default; repeat for AND filtering.
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Maximum returned results.
        #[arg(long, short = 'n', default_value_t = 30)]
        limit: usize,
        /// Case-sensitive grep, filename matching, and exact tag filters.
        #[arg(long)]
        case_sensitive: bool,
        /// Include readable raw originals and source pointers as ungoverned evidence.
        #[arg(long)]
        include_sources: bool,
        /// Include otherwise readable published pages outside the active lifecycle.
        #[arg(long)]
        include_inactive: bool,
        /// Image query for semantic or hybrid retrieval.
        #[arg(long)]
        image: Option<PathBuf>,
        /// Emit the complete labelled native Query result, including coverage and evidence.
        #[arg(long)]
        canonical: bool,
        /// Search independently indexed nested libraries and include root identity.
        #[arg(long)]
        recursive: bool,
    },
    /// Assemble published Rules that match the task's subjects.
    Rules {
        /// Exact subject identifiers. Repeat the flag or pass multiple values for a union.
        #[arg(long, required = true, num_args = 1..)]
        applies_to: Vec<String>,
        /// Maximum UTF-8 JSON bytes for the returned rules array.
        #[arg(long, default_value_t = 4096)]
        budget_bytes: usize,
    },
    /// Report maintenance counts for the selected published knowledge base.
    Health,
    /// List indexed files or the currently eligible published notebook pages.
    List {
        /// List published pages at their accepted History revision.
        #[arg(long)]
        pages: bool,
    },
    /// Read one eligible published notebook page, optionally at a cited revision.
    Read {
        /// Logical page ID relative to the notebook, without pages/ or the Markdown extension.
        page_id: String,
        /// Exact accepted History OID returned by search or listing.
        #[arg(long)]
        revision: Option<String>,
    },
    /// Inspect index coverage and recorded warnings without contacting the model.
    Status,
    /// Read or replace editable file tags and descriptions; reindex to publish changes.
    Metadata {
        /// Root-relative owned file path.
        path: String,
        /// Replacement exact tags; --clear-tags removes all editable tags.
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Remove editable tags (front matter tags remain governed by the document).
        #[arg(long, conflicts_with = "tags")]
        clear_tags: bool,
        /// Replacement description; omit to preserve it.
        #[arg(long)]
        description: Option<String>,
    },
    /// Generate a sanitized HTML preview from an owned document.
    Preview {
        /// Root-relative source path.
        path: String,
        /// Save HTML without overwriting, or print to stdout.
        #[arg(long, short)]
        output: Option<PathBuf>,
    },
    /// Extract an owned source to a separate Markdown file without overwriting.
    Convert {
        /// Root-relative source path.
        path: String,
        /// Destination Markdown file.
        #[arg(long, short)]
        output: PathBuf,
    },
    /// Export Markdown and HTML chapters as an EPUB3 archive without overwriting.
    ExportEpub {
        /// Destination EPUB archive.
        output: PathBuf,
        /// Optional title; defaults to the library name.
        #[arg(long)]
        title: Option<String>,
        /// Include contained relative image, audio, and video assets where supported.
        #[arg(long)]
        include_media: bool,
    },
    /// Inspect required local executables and optional embedding readiness.
    Doctor {
        /// Contact the configured local embedding provider and validate identity.
        #[arg(long)]
        embeddings: bool,
    },
    /// Serve agent tools over newline-delimited MCP JSON-RPC on stdin/stdout.
    ServeMcp,
    /// Serve the frozen command codec once a native handler is bound.
    Serve {
        /// Serve MCP 2025-11-25 on stdin and stdout.
        #[arg(long)]
        stdio: bool,
        /// Select nested local libraries before accepting agent requests.
        #[arg(long)]
        recursive: bool,
        /// Serve opt-in loopback HTTP.
        #[arg(long)]
        http: bool,
    },
    /// Proxy MCP stdio to a loopback daemon IPC address.
    Mcp {
        /// Read MCP from stdin and write MCP to stdout.
        #[arg(long)]
        stdio: bool,
        /// `127.0.0.1:port` of a daemon IPC listener. The address is not a grant.
        #[arg(long)]
        daemon: Option<String>,
    },
}

/// Existing CLI aliases and the six frozen native methods; hybrid selects native fusion.
#[derive(Clone, Copy, ValueEnum)]
enum QueryMode {
    Bm25,
    Literal,
    Regex,
    Grep,
    Files,
    Tags,
    Semantic,
    Hybrid,
}
impl QueryMode {
    fn name(self) -> &'static str {
        match self {
            Self::Bm25 => "bm25",
            Self::Literal => "literal",
            Self::Regex | Self::Grep => "regex",
            Self::Files => "files",
            Self::Tags => "tags",
            Self::Semantic => "semantic",
            Self::Hybrid => "hybrid",
        }
    }
}

/// Runs one operation and writes machine-readable errors without hiding failure exits.
fn main() -> ExitCode {
    let arguments = Arguments::parse_from(rg_arguments());
    let result = match &arguments.command {
        Operation::Rg { args } => omni_knowledge::local_rg::run(&arguments.root, args),
        _ => run(&arguments).map(|()| ExitCode::SUCCESS),
    };
    match result {
        Ok(status) => status,
        Err(error) => {
            let unbound = error.downcast_ref::<UnboundHandler>().is_some();
            if arguments.json {
                let mut report = serde_json::json!({"error":format!("{error:#}")});
                if matches!(
                    arguments.command,
                    Operation::List { pages: true } | Operation::Read { .. }
                ) {
                    report["code"] =
                        serde_json::json!(omni_knowledge::mcp_native::notebook_error_code(&error));
                }
                eprintln!("{report}");
            } else if unbound {
                eprintln!("{}", omni_knowledge::status::format_process_account(None));
                eprintln!("native authority handler is not bound");
            } else {
                eprintln!("Error: {error:#}");
            }
            // Drop the actual error before process termination. Its owned M3
            // PendingProcessing must finish foreground collection with all FDs,
            // source/stage objects and credit, including error-output failure.
            ExitCode::from(if matches!(arguments.command, Operation::Rg { .. }) {
                2
            } else if unbound {
                3
            } else {
                1
            })
        }
    }
}

/// Give ripgrep the original arguments after its command name, including global Omni flag names.
fn rg_arguments() -> Vec<std::ffi::OsString> {
    let mut args: Vec<_> = std::env::args_os().collect();
    let mut index = 1;
    while let Some(arg) = args.get(index) {
        if arg == "rg" {
            args.insert(index + 1, "--".into());
            break;
        }
        if !arg.as_encoded_bytes().starts_with(b"-") {
            break;
        }
        index += if arg == "--root" || arg == "-r" { 2 } else { 1 };
    }
    args
}

/// Executes the requested operation and returns errors to the process boundary.
fn run(arguments: &Arguments) -> Result<()> {
    if let Operation::Init { path, name } = &arguments.command {
        let kb = KnowledgeBase::init(path.as_deref().unwrap_or(&arguments.root), name)?;
        let report = kb.index(&IndexOptions::default())?;
        return print(
            &serde_json::json!({"root":kb.root,"index":report}),
            arguments.json,
        );
    }
    if matches!(arguments.command, Operation::ServeMcp) {
        return omni_knowledge::mcp::serve(&arguments.root);
    }
    if let Operation::Serve {
        stdio,
        http,
        recursive,
    } = &arguments.command
    {
        if !stdio && !http {
            bail!("choose serve --stdio or serve --http");
        }
        if *stdio && !*http {
            return omni_knowledge::mcp::serve_canonical(&arguments.root, *recursive);
        }
        return Err(UnboundHandler.into());
    }
    if let Operation::Mcp { stdio, daemon } = &arguments.command {
        if !stdio {
            bail!("mcp requires --stdio");
        }
        let Some(daemon) = daemon else {
            return omni_knowledge::mcp::serve_canonical(&arguments.root, false);
        };
        let address: std::net::SocketAddr = daemon
            .parse()
            .context("daemon address must be 127.0.0.1:port")?;
        if !address.ip().is_loopback() {
            bail!("daemon address must be loopback");
        }
        let stdin = std::io::stdin();
        let mut input = stdin.lock();
        let stdout = std::io::stdout();
        let mut output = stdout.lock();
        return knowledge_daemon::proxy_mcp(&mut input, &mut output, address).map_err(Into::into);
    }
    if let Operation::Doctor { embeddings: false } = arguments.command {
        let runtime = omni_knowledge::runtime::detect_runtime();
        return print(
            &serde_json::json!({"platform":std::env::consts::OS,"architecture":std::env::consts::ARCH,"ffmpeg":runtime.ffmpeg.is_some(),"ffprobe":runtime.ffprobe.is_some(),"runtime":runtime,"quick_look":Path::new("/usr/bin/qlmanage").exists(),"textutil":Path::new("/usr/bin/textutil").exists(),"ocr":"optional; no automatic OCR","hint":"omni doctor --embeddings --root LIBRARY validates the local model"}),
            arguments.json,
        );
    }
    let kb = KnowledgeBase::open(&arguments.root)?;
    anyhow::ensure!(
        kb.config.version == 2
            || matches!(
                arguments.command,
                Operation::List { pages: false }
                    | Operation::Status
                    | Operation::Preview { .. }
                    | Operation::Search { .. }
            ),
        "libraries created before 7852835 are pre-release format: re-run init and re-import; use a new empty library; inventory and preview remain available"
    );
    match &arguments.command {
        Operation::Add { files, tags } => {
            let mut paths = vec![];
            for source in files {
                paths.push(kb.import(source, tags)?);
            }
            let report = kb.index(&IndexOptions::default())?;
            print(
                &serde_json::json!({"imported":paths,"index":report}),
                arguments.json,
            )
        }
        Operation::Index {
            embeddings,
            force,
            recursive,
        } => {
            let mut libraries = vec![kb.clone()];
            if *recursive {
                libraries.extend(kb.children()?);
            }
            let mut reports = vec![];
            for library in libraries {
                let report = omni_knowledge::mcp_native::index_cli(
                    &library,
                    &IndexOptions {
                        embeddings: *embeddings,
                        force: *force,
                    },
                )?;
                reports.push(serde_json::json!({"root":library.root,"report":report}));
            }
            print(&reports, arguments.json)
        }
        Operation::JournalCompact {
            apply,
            undo,
            writer,
        } => {
            if *undo {
                let report = kb.undo_compact_journal(writer)?;
                print(&report, arguments.json)
            } else {
                let report = kb.compact_journal(writer, *apply)?;
                print(&report, arguments.json)
            }
        }
        Operation::Rules {
            applies_to,
            budget_bytes,
        } => omni_knowledge::mcp_native::run_governed(
            &kb,
            omni_knowledge::mcp_native::GovernedOperation::Rules {
                subjects: applies_to,
                budget_bytes: *budget_bytes,
            },
            &mut std::io::stdout().lock(),
        ),
        Operation::Health => omni_knowledge::mcp_native::run_governed(
            &kb,
            omni_knowledge::mcp_native::GovernedOperation::Health,
            &mut std::io::stdout().lock(),
        ),
        Operation::Validate { path, authoring } => {
            use knowledge_storage::okf::{Check, Conformance};

            let check = if *authoring {
                Check::Authoring
            } else {
                Check::Existing
            };
            let report = kb.validate_okf(path, check)?;
            print(&report, arguments.json)?;
            anyhow::ensure!(
                report.conformance != Conformance::Invalid,
                "OKF validation failed"
            );
            Ok(())
        }
        Operation::HistoryBind { .. }
        | Operation::Propose { .. }
        | Operation::Proposals { .. }
        | Operation::ProposalDiff { .. }
        | Operation::Publish { .. } => {
            let command = publication_command(&arguments.command)?;
            omni_knowledge::publication::run_cli(&kb, command, &mut std::io::stdout().lock())
        }
        Operation::Search {
            query,
            mode,
            tags,
            limit,
            case_sensitive,
            include_sources,
            include_inactive,
            image,
            recursive,
            canonical,
        } => {
            let mut libraries = vec![kb.clone()];
            if *recursive {
                libraries.extend(kb.children()?);
            }
            let host = omni_knowledge::mcp_native::NativeQueryHost::open(libraries, true)?;
            let mut request = omni_knowledge::mcp_native::legacy_request(
                &host,
                query,
                mode.name(),
                tags,
                *limit,
                *case_sensitive,
                image.is_some(),
            )?;
            if let omni_service::Command::Query { query } = &mut request.command {
                query.include_sources = *include_sources;
                query.include_inactive = *include_inactive;
            }
            let mut output = std::io::stdout().lock();
            host.with_query(&request, |reply| {
                let notice = if !*canonical && !reply.is_error() {
                    reply.partial_notice()?
                } else {
                    None
                };
                if *canonical && !reply.is_error() {
                    reply.write_search(&mut output)?;
                } else if arguments.json {
                    reply.write_legacy(&mut output)?;
                } else {
                    reply.write_text(&mut output)?;
                }
                output.write_all(b"\n")?;
                output.flush()?;
                if let Some(cause) = reply.error_cause() {
                    bail!("native query refused: {cause:#}");
                }
                if let Some(notice) = notice {
                    let mut stderr = std::io::stderr().lock();
                    writeln!(stderr, "{notice}")?;
                    stderr.flush()?;
                }
                Ok(())
            })
        }
        Operation::List { pages: false } => {
            if let Some(index) = omni_knowledge::mcp_native::open_index_metadata(&kb)? {
                return write_index_list(std::io::stdout().lock(), arguments.json, |visit| {
                    index.visit_indexed_files(visit)
                });
            }
            print(
                &kb.list()?
                    .iter()
                    .map(omni_knowledge::FileRecord::metadata_summary)
                    .collect::<Vec<_>>(),
                arguments.json,
            )
        }
        Operation::List { pages: true } => {
            omni_knowledge::mcp_native::NativeQueryHost::write_notebook_cli(
                kb,
                omni_knowledge::mcp_native::NotebookCommand::List {
                    include_inactive: false,
                },
                arguments.json,
                &mut std::io::stdout().lock(),
            )
        }
        Operation::Read { page_id, revision } => {
            omni_knowledge::mcp_native::NativeQueryHost::write_notebook_cli(
                kb,
                omni_knowledge::mcp_native::NotebookCommand::Read {
                    page_id,
                    revision: revision.as_deref(),
                    include_inactive: false,
                },
                arguments.json,
                &mut std::io::stdout().lock(),
            )
        }
        Operation::Status => print(
            &omni_knowledge::mcp_native::index_status(&kb)?,
            arguments.json,
        ),
        Operation::Metadata {
            path,
            tags,
            clear_tags,
            description,
        } => {
            if *clear_tags || !tags.is_empty() || description.is_some() {
                let current = kb.metadata(path)?;
                let replacement = if *clear_tags {
                    vec![]
                } else if tags.is_empty() {
                    current.tags
                } else {
                    tags.clone()
                };
                kb.set_metadata(path, &replacement, description.as_deref())?;
            }
            print(&kb.metadata(path)?, arguments.json)
        }
        Operation::Preview { path, output } => {
            let html = extract::preview_html(&kb.resolve(path)?, omni_knowledge::MAX_TEXT_BYTES)?;
            if let Some(destination) = output {
                write_new(destination, &html)?;
                print(&serde_json::json!({"output":destination}), arguments.json)
            } else if arguments.json {
                print(&serde_json::json!({"html":html}), true)
            } else {
                println!("{html}");
                Ok(())
            }
        }
        Operation::Convert { path, output } => {
            let extracted = extract::extract(&kb.resolve(path)?, omni_knowledge::MAX_TEXT_BYTES)?;
            if extracted.text.is_empty() {
                bail!(
                    "no text extracted; source retained: {}",
                    extracted.warnings.join("; ")
                );
            }
            write_new(output, &extracted.text)?;
            print(
                &serde_json::json!({"output":output,"status":extracted.status,"warnings":extracted.warnings}),
                arguments.json,
            )
        }
        Operation::ExportEpub {
            output,
            title,
            include_media,
        } => {
            let count = epub::export_epub(
                &kb.root,
                output,
                title.as_deref().unwrap_or(&kb.config.name),
                *include_media,
            )?;
            print(
                &serde_json::json!({"output":output,"chapters":count}),
                arguments.json,
            )
        }
        Operation::Doctor { embeddings: true } => {
            let config = kb
                .config
                .embedding
                .as_ref()
                .context("embedding provider not configured")?;
            print(
                &embedding::EmbeddingClient::new(config)?.health()?,
                arguments.json,
            )
        }
        Operation::Rg { .. }
        | Operation::Init { .. }
        | Operation::ServeMcp
        | Operation::Serve { .. }
        | Operation::Mcp { .. }
        | Operation::Doctor { embeddings: false } => unreachable!(),
    }
}

/// Translate the parsed local CLI options to the native publication entry point.
fn publication_command(operation: &Operation) -> Result<omni_knowledge::publication::Command<'_>> {
    use knowledge_history::{Confirmation, Oid};
    use omni_knowledge::publication::{Command, Draft};

    Ok(match operation {
        Operation::HistoryBind {
            baseline,
            name,
            email,
            unsigned: true,
        } => Command::Bind {
            baseline,
            name,
            email,
        },
        Operation::Propose {
            operation_id,
            proposal_id,
            base,
            path,
            file,
            agent,
        } => Command::Propose(Draft {
            operation: operation_id,
            proposal: proposal_id,
            base: Oid::parse(base)?,
            path,
            file,
            agent,
        }),
        Operation::Proposals { after, limit } => Command::Proposals {
            after: after.as_deref(),
            limit: *limit,
        },
        Operation::ProposalDiff { proposal_id } => Command::Diff(proposal_id),
        Operation::Publish {
            operation_id,
            proposal_id,
            base,
            candidate,
            diff_digest,
        } => Command::Publish {
            operation: operation_id,
            confirmation: Confirmation {
                proposal_id: proposal_id.clone(),
                base: Oid::parse(base)?,
                candidate: Oid::parse(candidate)?,
                diff_digest: diff_digest.clone(),
            },
        },
        _ => bail!("invalid publication command"),
    })
}

/// Writes one JSON row at a time and closes the array before returning a scan refusal.
fn write_index_list(
    mut output: impl Write,
    compact: bool,
    scan: impl FnOnce(&mut dyn FnMut(serde_json::Value) -> Result<()>) -> Result<()>,
) -> Result<()> {
    output.write_all(b"[")?;
    let mut first = true;
    let result = scan(&mut |row| {
        if !first {
            output.write_all(b",")?;
        }
        first = false;
        if compact {
            serde_json::to_writer(&mut output, &row)?;
        } else {
            output.write_all(b"\n")?;
            serde_json::to_writer_pretty(&mut output, &row)?;
        }
        Ok(())
    });
    if !compact && !first {
        output.write_all(b"\n")?;
    }
    output.write_all(b"]\n")?;
    output.flush()?;
    result
}

/// Prints serializable values as structured JSON or readable indented JSON.
fn print<T: Serialize>(value: &T, compact: bool) -> Result<()> {
    if compact {
        println!("{}", serde_json::to_string(value)?);
    } else {
        println!("{}", serde_json::to_string_pretty(value)?);
    }
    Ok(())
}

/// Creates a user-requested output atomically without replacing an existing file.
fn write_new(path: &Path, text: &str) -> Result<()> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .context("output exists or cannot be created")?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod index_list_tests {
    use super::*;

    /// A refusal after the first row stays an error and leaves a valid JSON array.
    #[test]
    fn closes_json_on_late_scan_refusal() {
        for compact in [true, false] {
            let row = serde_json::json!({"path": "raw/visible.md"});
            let mut output = Vec::new();
            let error = write_index_list(&mut output, compact, |visit| {
                visit(row.clone())?;
                bail!("index selection changed")
            })
            .unwrap_err();
            assert_eq!(error.to_string(), "index selection changed");
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&output).unwrap(),
                serde_json::json!([row])
            );
        }
    }
}
