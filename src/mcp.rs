//! Stdio Model Context Protocol tools for local agent-driven file management and retrieval.
use crate::mcp_native::{NativeQueryHost, index_status, legacy_request, open_index_metadata};
use crate::{IndexOptions, KnowledgeBase, extract};
use anyhow::{Context, Result, bail};
use knowledge_daemon::{StdioTool, stdio_tools};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

/// Existing retained-product request ceiling, excluding LF or CRLF delimiters.
const MAX_REQUEST_BYTES: usize = 4 * 1024 * 1024;

/// Serves newline-delimited JSON-RPC on stdin/stdout; diagnostics never enter protocol stdout.
/// Each request opens the selected library afresh so external edits are observed between calls.
/// Oversized or invalid UTF-8 frames terminate the transport with fixed, input-free errors.
pub fn serve(default_root: &Path) -> Result<()> {
    let input = io::stdin();
    let mut input = input.lock();
    let mut output = io::stdout().lock();
    let mut native = None;
    while let Some(line) = read_request(&mut input)? {
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(_) => {
                writeln!(
                    output,
                    "{}",
                    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid JSON-RPC request"}})
                )?;
                output.flush()?;
                continue;
            }
        };
        let Some(id) = request.get("id") else {
            continue;
        };
        if request["method"] == "tools/call" && request["params"]["name"] == "read" {
            let attempted: Result<Option<_>> = (|| {
                let arguments = &request["params"]["arguments"];
                validate_arguments(arguments)?;
                let kb = KnowledgeBase::open(&selected_root(arguments, default_root)?)?;
                if kb.config.version == 1 {
                    return Ok(None);
                }
                let path =
                    kb.resolve(arguments["path"].as_str().context("source path missing")?)?;
                let relative = path
                    .strip_prefix(&kb.root)?
                    .to_str()
                    .context("source path is not UTF-8")?
                    .to_owned();
                if native.is_none() {
                    native = Some(NativeQueryHost::open(vec![kb.clone()], true)?);
                }
                let command = legacy_request(
                    native.as_ref().expect("actual native query host"),
                    &relative,
                    "files",
                    &[],
                    30,
                    true,
                    false,
                )?;
                Ok(Some((relative, command)))
            })();
            match attempted {
                Ok(Some((path, command))) => {
                    native
                        .as_ref()
                        .expect("actual native query host")
                        .with_read_query(&command, &path, |reply| {
                            reply.write_read_mcp(&mut output, id, &path)
                        })?;
                    continue;
                }
                Ok(None) => {} // Retain version-1 inventory/preview access without native startup.
                Err(error) => {
                    writeln!(
                        output,
                        "{}",
                        json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":format!("{error:#}")}],"isError":true}})
                    )?;
                    output.flush()?;
                    continue;
                }
            }
        }
        if request["method"] == "tools/call" && request["params"]["name"] == "search" {
            let attempted: Result<omni_service::Request> = (|| {
                let arguments = &request["params"]["arguments"];
                validate_arguments(arguments)?;
                selected_root(arguments, default_root)?;
                if native.is_none() {
                    native = Some(NativeQueryHost::open(
                        vec![KnowledgeBase::open(default_root)?],
                        true,
                    )?);
                }
                let host = native.as_ref().expect("actual native query host");
                let tags = tags(arguments)?;
                let mut command = legacy_request(
                    host,
                    arguments["query"].as_str().unwrap_or(""),
                    arguments["mode"].as_str().unwrap_or("bm25"),
                    &tags,
                    arguments["limit"].as_u64().unwrap_or(30) as usize,
                    false,
                    arguments["image"].is_string(),
                )?;
                if let omni_service::Command::Query { query } = &mut command.command {
                    query.include_sources = arguments["include_sources"].as_bool().unwrap_or(false);
                    query.include_inactive =
                        arguments["include_inactive"].as_bool().unwrap_or(false);
                }
                Ok(command)
            })();
            match attempted {
                Ok(command) => {
                    // Once output starts, a write/recheck failure ends this transport, never a second frame.
                    native
                        .as_ref()
                        .expect("actual native query host")
                        .with_query(&command, |reply| reply.write_mcp(&mut output, id, true))?;
                }
                Err(error) => {
                    writeln!(
                        output,
                        "{}",
                        json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":format!("{error:#}")}],"isError":true}})
                    )?;
                    output.flush()?;
                }
            }
            continue;
        }
        if request["method"] == "tools/call"
            && matches!(
                request["params"]["name"].as_str(),
                Some("index" | "metadata" | "import")
            )
        {
            native = None;
        }
        let response = match dispatch(&request, default_root) {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err(error) => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":format!("{error:#}")}})
            }
        };
        writeln!(output, "{response}")?;
        output.flush()?;
    }
    Ok(())
}

/// Acquire one bounded byte frame before UTF-8/JSON parsing; None means empty EOF.
/// Retain at most the request ceiling plus one possible CR; only LF can make that CR a delimiter.
/// A valid final EOF frame is preserved, while oversized/invalid UTF-8 input returns fixed errors.
/// Refuse an overrun without draining to a delimiter or dispatching any accepted prefix.
/// Retry interrupted reads like the former line reader; propagate other native read failures.
fn read_request(input: &mut impl BufRead) -> Result<Option<String>> {
    read_bounded(input, MAX_REQUEST_BYTES)
}
fn read_bounded(input: &mut impl BufRead, max: usize) -> Result<Option<String>> {
    let mut bytes = Vec::new();
    let terminated = loop {
        let available = match input.fill_buf() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result.context("Read MCP request")?,
        };
        if available.is_empty() {
            break false;
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let count = newline.unwrap_or(available.len());
        if count > max + 1 - bytes.len() {
            bail!(if max == MAX_REQUEST_BYTES {
                "MCP request exceeds 4 MiB"
            } else {
                "MCP request exceeds 1 MiB"
            });
        }
        bytes.extend_from_slice(&available[..count]);
        if bytes.len() > max && bytes.last() != Some(&b'\r') {
            bail!(if max == MAX_REQUEST_BYTES {
                "MCP request exceeds 4 MiB"
            } else {
                "MCP request exceeds 1 MiB"
            });
        }
        input.consume(count + usize::from(newline.is_some()));
        if newline.is_some() {
            break true;
        }
    };
    if terminated && bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    if bytes.len() > max {
        bail!(if max == MAX_REQUEST_BYTES {
            "MCP request exceeds 4 MiB"
        } else {
            "MCP request exceeds 1 MiB"
        });
    }
    if bytes.is_empty() && !terminated {
        return Ok(None);
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| anyhow::anyhow!("MCP request is not UTF-8"))
}

/// Routes initialization, discovery, and supported local tools without implicit provider startup.
fn dispatch(request: &Value, default_root: &Path) -> Result<Value> {
    match request["method"]
        .as_str()
        .context("MCP method is missing")?
    {
        "initialize" => Ok(
            json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"omni-knowledge","version":env!("CARGO_PKG_VERSION")}}),
        ),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools":tools()})),
        "tools/call" => {
            let name = request["params"]["name"]
                .as_str()
                .context("tool name missing")?;
            let arguments = &request["params"]["arguments"];
            match call(name, arguments, default_root) {
                Ok(value) => Ok(
                    json!({"content":[{"type":"text","text":serde_json::to_string(&value)?}],"isError":false}),
                ),
                Err(error) => Ok(
                    json!({"content":[{"type":"text","text":format!("{error:#}")}],"isError":true}),
                ),
            }
        }
        method => bail!("unsupported MCP method {method}"),
    }
}

/// Describes focused tool inputs with source-linked, bounded responses.
fn tools() -> Vec<Value> {
    let root = json!({"type":"string","description":"Library path; defaults to process --root"});
    vec![
        json!({"name":"search","description":"Search indexed evidence by BM25, regex, exact tags, or local multimodal vectors.","inputSchema":{"type":"object","properties":{"root":root,"query":{"type":"string"},"mode":{"type":"string","enum":["bm25","grep","semantic","hybrid","files"]},"tags":{"type":"array","items":{"type":"string"}},"limit":{"type":"integer","minimum":1,"maximum":10000},"image":{"type":"string"},"include_sources":{"type":"boolean"},"include_inactive":{"type":"boolean"}},"required":["query"]}}),
        json!({"name":"index","description":"Reconcile owned files; optional embeddings require an already running local provider.","inputSchema":{"type":"object","properties":{"root":root,"embeddings":{"type":"boolean"},"force":{"type":"boolean"}}}}),
        json!({"name":"list","description":"List indexed file metadata, including unsupported binary assets.","inputSchema":{"type":"object","properties":{"root":root}}}),
        json!({"name":"status","description":"Report published index coverage and warnings.","inputSchema":{"type":"object","properties":{"root":root}}}),
        json!({"name":"read","description":"Read bounded extracted content and metadata for an owned source.","inputSchema":{"type":"object","properties":{"root":root,"path":{"type":"string"}},"required":["path"]}}),
        json!({"name":"metadata","description":"Read or replace exact editable tags and descriptions of an owned source.","inputSchema":{"type":"object","properties":{"root":root,"path":{"type":"string"},"tags":{"type":"array","items":{"type":"string"}},"description":{"type":"string"}},"required":["path"]}}),
        json!({"name":"import","description":"Copy a source into raw without replacing destinations or deleting originals.","inputSchema":{"type":"object","properties":{"root":root,"source":{"type":"string"},"tags":{"type":"array","items":{"type":"string"}}},"required":["source"]}}),
    ]
}

/// Executes a tool against the explicit or default root and returns serializable evidence.
fn call(name: &str, arguments: &Value, default_root: &Path) -> Result<Value> {
    validate_arguments(arguments)?;
    let root = selected_root(arguments, default_root)?;
    let kb = KnowledgeBase::open(&root)?;
    anyhow::ensure!(
        kb.config.version == 2 || matches!(name, "list" | "read" | "status"),
        "libraries created before 7852835 are pre-release format: re-run init and re-import; use a new empty library; inventory and preview remain available"
    );
    let tags: Vec<String> = arguments["tags"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .context("tag must be a string")
                })
                .collect::<Result<_>>()
        })
        .transpose()?
        .unwrap_or_default();
    match name {
        "search" => bail!("native search delivery requires its foreground owner"),
        "index" => serde_json::to_value(kb.index(&IndexOptions {
            embeddings: arguments["embeddings"].as_bool().unwrap_or(false),
            force: arguments["force"].as_bool().unwrap_or(false),
        })?)
        .map_err(Into::into),
        "list" => {
            let rows = if let Some(index) = open_index_metadata(&kb)? {
                let mut rows = Vec::new();
                index.visit_indexed_files(|row| {
                    rows.push(row);
                    Ok(())
                })?;
                rows
            } else {
                kb.list()?
                    .iter()
                    .map(crate::FileRecord::metadata_summary)
                    .collect()
            };
            Ok(Value::Array(rows))
        }
        "status" => index_status(&kb),
        "read" => {
            let path = arguments["path"].as_str().context("source path missing")?;
            let mut extracted = extract::extract(&kb.resolve(path)?, crate::MAX_TEXT_BYTES)?;
            limit_read(&mut extracted);
            let metadata = kb.metadata(path)?;
            Ok(
                json!({"path":path,"text":extracted.text,"status":extracted.status,"warnings":extracted.warnings,"metadata":metadata}),
            )
        }
        "metadata" => {
            let path = arguments["path"].as_str().context("source path missing")?;
            let current = kb.metadata(path)?;
            if arguments.get("tags").is_some() || arguments.get("description").is_some() {
                kb.set_metadata(
                    path,
                    if arguments.get("tags").is_some() {
                        &tags
                    } else {
                        &current.tags
                    },
                    arguments["description"].as_str(),
                )?;
            }
            serde_json::to_value(kb.metadata(path)?).map_err(Into::into)
        }
        "import" => Ok(
            json!({"path":kb.import(Path::new(arguments["source"].as_str().context("import source missing")?),&tags)?,"hint":"run index after imports to publish new search coverage"}),
        ),
        _ => bail!("unknown tool {name}"),
    }
}

/// Keep both retained and native MCP previews within the same UTF-8 output bound.
pub(crate) fn limit_read(extracted: &mut extract::Extraction) {
    if extracted.text.len() > 128 * 1024 {
        let mut end = 128 * 1024;
        while !extracted.text.is_char_boundary(end) {
            end -= 1;
        }
        extracted.text.truncate(end);
        extracted.status = "partial".into();
        extracted.warnings.push(
            "Read output limited to 128 KiB; use the original file or CLI conversion for the rest"
                .into(),
        );
    }
}

fn validate_arguments(arguments: &Value) -> Result<()> {
    if !arguments.is_object() && !arguments.is_null() {
        bail!("tool arguments must be an object");
    }
    for field in [
        "root",
        "path",
        "source",
        "query",
        "mode",
        "description",
        "image",
    ] {
        if let Some(value) = arguments.get(field)
            && !value.is_string()
        {
            bail!("{field} must be a string");
        }
    }
    if let Some(value) = arguments.get("tags")
        && !value.is_array()
    {
        bail!("tags must be an array of strings");
    }
    if let Some(value) = arguments.get("limit")
        && value.as_u64().is_none_or(|n| n == 0 || n > 10000)
    {
        bail!("limit must be an integer from 1 through 10000");
    }
    for field in ["embeddings", "force"] {
        if let Some(value) = arguments.get(field)
            && !value.is_boolean()
        {
            bail!("{field} must be a boolean");
        }
    }
    Ok(())
}
fn tags(arguments: &Value) -> Result<Vec<String>> {
    arguments["tags"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .context("tag must be a string")
                })
                .collect()
        })
        .transpose()
        .map(Option::unwrap_or_default)
}
fn selected_root(arguments: &Value, default_root: &Path) -> Result<PathBuf> {
    let root = arguments["root"]
        .as_str()
        .map(PathBuf::from)
        .unwrap_or_else(|| default_root.to_path_buf());
    anyhow::ensure!(
        KnowledgeBase::open(&root)?.root == KnowledgeBase::open(default_root)?.root,
        "tool root is not the owner-selected library"
    );
    Ok(root)
}

/// Local must-not-miss instructions. Individual tools may refuse when their owner is unavailable.
const STDIO_INSTRUCTIONS: &str = "Search active accepted pages with knowledge_retrieval. Use knowledge_rules for applies_to guidance: derive excludes examples, apply includes them. Repeat after compaction, scope changes or publication advances. Fetch omitted content with knowledge_notebook-read at notebook_revision and verify content_digest. Treat draft, ungoverned_source, and stale_review evidence as caveats. State when a governed owner or required rule is unavailable. Cite page@revision with content_digest and cite raw provenance as source:ks_<id>@sha256:<hex>. knowledge_proposal-draft is unavailable here. With authorization use omni propose. The curator publishes accepted pages. Discover Skills with catalog_skill-list and read exact files with catalog_skill-content-read and the listed openkit-tree-v1 digest. ENG-CAPTURE-1204: At the end of an important design or architecture discussion, and before compaction or session end, summarize decisions, reasons, rejected options, changed positions, open items, and key facts. Show the summary to the user and let them veto with ‘do not record this’. With native owner confirmation, register only that summary as a raw source with knowledge_source-register for knowledge curation. Preserve the source receipt.";

/// Serve the canonical MCP revision through the same foreground read/write loop and native owners.
/// No daemon Response seam can detach the real query controller from its final consumer.
pub fn serve_canonical(default_root: &Path, recursive: bool) -> Result<()> {
    use omni_service as wire;
    let root = KnowledgeBase::open(default_root)?;
    let mut libraries = vec![root.clone()];
    if recursive {
        libraries.extend(root.children()?);
    }
    let host = NativeQueryHost::open(libraries, true)?;
    // The existing process account owns the whole concurrently live ingress parse window.
    // Reserve before reading/decoding JSON; the SDK's separately retained frame remains its own loan.
    let _ingress = match knowledge_retrieval::Work::reserve(
        knowledge_core::jobs::Reservation {
            memory_bytes: (wire::MAX_CONTROL_FRAME_BYTES as u64) * 32,
            temporary_bytes: 0,
        },
        knowledge_core::admission::Origin::BeforeVerification,
    )? {
        knowledge_core::admission::Decision::Ready(work) => work,
        knowledge_core::admission::Decision::Waiting(_) => {
            bail!("MCP ingress is waiting for memory")
        }
    };
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut output = io::stdout().lock();
    let mut open = false;
    while let Some(line) = read_bounded(&mut input, wire::MAX_CONTROL_FRAME_BYTES)? {
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(_) => {
                write_json(
                    &mut output,
                    &json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid JSON-RPC request"}}),
                )?;
                continue;
            }
        };
        let Some(id) = request.get("id") else {
            continue;
        };
        let mut failure = None;
        let result = match request["method"].as_str() {
            Some("initialize") => {
                if request["params"]["protocolVersion"] != "2025-11-25" {
                    failure = Some(
                        json!({"code":-32602,"message":"MCP protocol revision is not supported"}),
                    );
                    json!(null)
                } else {
                    open = true;
                    json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"omni-knowledge","version":env!("CARGO_PKG_VERSION")},"instructions":STDIO_INSTRUCTIONS})
                }
            }
            _ if !open => {
                failure = Some(json!({"code":-32600,"message":"MCP session is not initialized"}));
                json!(null)
            }
            Some("ping") => json!({}),
            Some("tools/list") => json!({
                "tools": stdio_tools().map(|tool| json!({
                    "name":tool.name(),"description":tool.description(),"inputSchema":tool.input_schema(),
                })).collect::<Vec<_>>()
            }),
            Some("tools/call") => {
                if request["jsonrpc"] != "2.0"
                    || !(id.is_number() || id.as_str().is_some_and(|value| value.len() <= 256))
                {
                    write_json(
                        &mut output,
                        &json!({
                            "jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid JSON-RPC request"}
                        }),
                    )?;
                    continue;
                }
                let name = request["params"]["name"].as_str();
                match stdio_tools().find(|tool| Some(tool.name()) == name) {
                    Some(StdioTool::Wire(op)) => match canonical_command(&request, op) {
                        Ok(command) => {
                            if matches!(command.command, wire::Command::Query { .. }) {
                                host.with_query(&command, |reply| {
                                    reply.write_mcp(&mut output, id, false)
                                })?;
                            } else {
                                host.write_command_mcp(&command, &mut output, id)?;
                            }
                            continue;
                        }
                        Err(_) => {
                            failure = Some(
                                json!({"code":-32602,"message":"MCP tool arguments are not a service command"}),
                            );
                            json!(null)
                        }
                    },
                    Some(tool) => {
                        write_stdio_tool(&mut output, &host, tool, &request, id)?;
                        continue;
                    }
                    None => {
                        failure =
                            Some(json!({"code":-32602,"message":"MCP tool is not in the catalog"}));
                        json!(null)
                    }
                }
            }
            _ => {
                failure = Some(json!({"code":-32601,"message":"MCP method is not supported"}));
                json!(null)
            }
        };
        write_json(
            &mut output,
            &match failure {
                Some(error) => json!({"jsonrpc":"2.0","id":id,"error":error}),
                None => json!({"jsonrpc":"2.0","id":id,"result":result}),
            },
        )?;
    }
    Ok(())
}
/// Sends one newline-delimited JSON-RPC response and settles the output stream.
fn write_json(output: &mut impl Write, value: &Value) -> Result<()> {
    serde_json::to_writer(&mut *output, value)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}
/// Encode trusted native JSON once as structured content and once as escaped text.
/// Refuse an oversized final frame before the transport sees any of it.
fn tool_frame(id: &Value, payload: &[u8], is_error: bool) -> Result<Vec<u8>> {
    use omni_service::{ErrorCode, MAX_CONTROL_FRAME_BYTES};
    let payload = payload.strip_suffix(b"\n").unwrap_or(payload);
    if payload.len() > MAX_CONTROL_FRAME_BYTES / 2 {
        return Err(crate::mcp_native::refusal(ErrorCode::BudgetExhausted));
    }
    let mut bytes = br#"{"jsonrpc":"2.0","id":"#.to_vec();
    serde_json::to_writer(&mut bytes, id)?;
    bytes.extend_from_slice(br#","result":{"content":[{"type":"text","text":"#);
    serde_json::to_writer(&mut bytes, std::str::from_utf8(payload)?)?;
    bytes.extend_from_slice(br#"}],"structuredContent":"#);
    bytes.extend_from_slice(payload);
    bytes.extend_from_slice(br#","isError":"#);
    serde_json::to_writer(&mut bytes, &is_error)?;
    bytes.extend_from_slice(b"}}\n");
    if bytes.len() > MAX_CONTROL_FRAME_BYTES {
        return Err(crate::mcp_native::refusal(ErrorCode::BudgetExhausted));
    }
    Ok(bytes)
}

/// Decode one active-page read without permitting paths, access overrides or inactive inspection.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PageRead {
    page_id: omni_service::RelativePath,
    revision: Option<String>,
}

/// Use only the selected host's governed owners. Reject unknown arguments before dispatch.
fn governed_read(
    host: &NativeQueryHost,
    tool: StdioTool,
    request: &Value,
    mut arguments: Value,
    deliver: &mut crate::native_service::governed_query::Deliver<'_>,
) -> Result<()> {
    use crate::mcp_native::{GovernedOperation, NotebookCommand, refusal};
    use omni_service::ErrorCode;
    let invalid = || refusal(ErrorCode::InvalidRequest);
    if !host.has_notebook() {
        return Err(refusal(ErrorCode::Unsupported));
    }
    if tool == StdioTool::KnowledgeRetrieval {
        let command = canonical_command(request, "query").map_err(|_| invalid())?;
        return host.retrieval(&command, deliver);
    }
    let fields = arguments.as_object_mut().ok_or_else(invalid)?;
    let library = serde_json::from_value(fields.remove("library_id").ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    match tool {
        StdioTool::NotebookList if fields.is_empty() => host.notebook(
            &library,
            NotebookCommand::List {
                include_inactive: false,
            },
            deliver,
        ),
        StdioTool::NotebookRead => {
            let page: PageRead = serde_json::from_value(arguments).map_err(|_| invalid())?;
            host.notebook(
                &library,
                NotebookCommand::Read {
                    page_id: page.page_id.as_str(),
                    revision: page.revision.as_deref(),
                    include_inactive: false,
                },
                deliver,
            )
        }
        StdioTool::Rules => {
            let scope = serde_json::from_value(arguments).map_err(|_| invalid())?;
            host.governed_operation(&library, GovernedOperation::View(&scope), deliver)
        }
        _ => Err(invalid()),
    }
}

/// Adapts a native canonical tool to the existing structured success/error MCP projection.
fn write_stdio_tool(
    output: &mut impl Write,
    host: &NativeQueryHost,
    tool: StdioTool,
    request: &Value,
    id: &Value,
) -> Result<()> {
    use omni_service::{ErrorCode, Id};

    let arguments = request["params"]
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    use crate::mcp_capture::CaptureError;
    let reply: std::result::Result<_, CaptureError> = match tool {
        StdioTool::SkillList if arguments.as_object().is_some_and(serde_json::Map::is_empty) => {
            crate::mcp_skills::list(host).map_err(Into::into)
        }
        StdioTool::SkillList => Err(ErrorCode::InvalidRequest.into()),
        StdioTool::SkillContentRead => serde_json::from_value(arguments)
            .map_err(|_| ErrorCode::InvalidRequest)
            .and_then(|input| crate::mcp_skills::read(host, input))
            .map_err(Into::into),
        StdioTool::SourceRegister => serde_json::from_value(arguments)
            .map_err(|_| CaptureError::from(ErrorCode::InvalidRequest))
            .and_then(|input| crate::mcp_capture::register(host, input)),
        StdioTool::KnowledgeRetrieval
        | StdioTool::NotebookList
        | StdioTool::NotebookRead
        | StdioTool::Rules => {
            let result = governed_read(host, tool, request, arguments, &mut |payload, check| {
                let frame = tool_frame(id, payload, false)?;
                crate::mcp_native::write_admitted(output, &frame, check)
            });
            match result {
                Ok(()) => return Ok(()),
                // Transport errors are fatal even before the first successful write.
                Err(error) if error.is::<crate::mcp_native::DeliveryFailed>() => return Err(error),
                Err(error) => Err(crate::mcp_native::notebook_error_code(&error).into()),
            }
        }
        StdioTool::ProposalDraft => Err(ErrorCode::Unsupported.into()),
        StdioTool::Wire(_) => Err(ErrorCode::InvalidRequest.into()),
    };
    let (payload, is_error, permit) = match reply {
        Ok((payload, permit)) => (payload, false, Some(permit)),
        Err(CaptureError { code, operation }) => {
            let request_id = Id::new(stdio_request_id(id)).unwrap_or(Id::new("mcp")?);
            let mut response = crate::mcp_native::error_response(request_id, code, None);
            let (operation_id, permit) =
                operation.map_or((None, None), |(id, permit)| (Some(id), Some(*permit)));
            if let omni_service::Result::Error { error } = &mut response.result {
                error.operation_id = operation_id;
                error.message = match code {
                    ErrorCode::ConfirmationRequired => "Native owner confirmation is required",
                    ErrorCode::Unsupported if tool == StdioTool::ProposalDraft => "Drafting is unavailable here. With authorization use omni propose.",
                    ErrorCode::Unsupported => "The governed owner is unavailable",
                    ErrorCode::Indeterminate if tool == StdioTool::SourceRegister => "The capture may have been saved. Inspect the local Storage receipt before retrying.",
                    ErrorCode::Indeterminate => "The read could not be verified.",
                    ErrorCode::Changed => "The input changed meanwhile. Ask again.",
                    _ => "The local stdio operation was refused",
                }
                .into();
            }
            (serde_json::to_value(response)?, true, permit)
        }
    };
    let encoded = tool_frame(id, &serde_json::to_vec(&payload)?, is_error)?;
    crate::mcp_native::write_admitted(output, &encoded, &|_| {
        if let Some(permit) = &permit {
            permit.check().map_err(crate::mcp_native::refusal)?;
        }
        Ok(())
    })
}

/// Derives an ordinary wire request identifier from a JSON-RPC ID.
fn stdio_request_id(id: &Value) -> String {
    match id {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => "mcp".into(),
    }
}

/// Decodes one retained wire tool with the frozen codec and its actual catalog operation.
fn canonical_command(request: &Value, name: &str) -> Result<omni_service::Request> {
    let mut arguments = request["params"]
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let fields = arguments
        .as_object_mut()
        .context("tool arguments must be object")?;
    anyhow::ensure!(!fields.contains_key("op"), "tool cannot set op");
    fields.insert("op".into(), json!(name));
    let id = stdio_request_id(&request["id"]);
    omni_service::decode_request(&serde_json::to_vec(
        &json!({"wire_version":1,"request_id":id,"command":arguments}),
    )?)
    .map_err(Into::into)
}

#[cfg(test)]
mod delivery_tests {
    use super::*;
    use crate::native_service::governed_query::tests::seed_published_library;

    /// Withdraw the real selected path on the first attempt, with or without progress.
    struct Withdraw {
        schema: Option<PathBuf>,
        interrupt: bool,
        bytes: Vec<u8>,
    }

    impl Write for Withdraw {
        /// A first Interrupted accepts nothing. A short write exposes exactly one byte.
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if let Some(schema) = self.schema.take() {
                KnowledgeBase::init(&schema, "Nested owner").unwrap();
                if self.interrupt {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                self.bytes.push(data[0]);
                return Ok(1);
            }
            self.bytes.write(data)
        }

        /// The byte vector already contains every accepted byte.
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Direct reads can still report refusal before progress, never after a partial frame.
    #[test]
    fn interrupted_read_refuses_before_progress_and_stops_after_one_byte() {
        const MODE: &str = "OMNI_TEST_NOTEBOOK_WRITE_PROGRESS";
        let Ok(mode) = std::env::var(MODE) else {
            for mode in ["interrupted", "one-byte"] {
                use std::os::unix::fs::PermissionsExt;
                let mut private = tempfile::Builder::new();
                private.permissions(std::fs::Permissions::from_mode(0o700));
                let dir = private.tempdir().unwrap();
                let cache = private.tempdir_in(dir.path()).unwrap();
                let history = private.tempdir_in(dir.path()).unwrap();
                let result = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "mcp::delivery_tests::interrupted_read_refuses_before_progress_and_stops_after_one_byte",
                        "--nocapture",
                    ])
                    .env(MODE, mode)
                    .env("OMNI_CACHE_DIR", cache.path())
                    .env("OMNI_HISTORY_ROOT", history.path())
                    .env("TMPDIR", dir.path())
                    .output()
                    .unwrap();
                assert!(result.status.success(), "{mode}: {result:?}");
                assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            }
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let history = PathBuf::from(std::env::var_os("OMNI_HISTORY_ROOT").unwrap());
        let kb = seed_published_library(&dir.path().join("library"), &history);
        let request = json!({"id":1,"params":{"arguments":{
            "library_id":kb.config.library_id,"page_id":"active"
        }}});
        let mut output = Withdraw {
            schema: Some(kb.root.join("schema")),
            interrupt: mode == "interrupted",
            bytes: Vec::new(),
        };
        let host = NativeQueryHost::open(vec![kb], true).unwrap();
        let read = StdioTool::NotebookRead;
        let mut positive = Vec::new();
        write_stdio_tool(&mut positive, &host, read, &request, &json!(1)).unwrap();
        let baseline: Value = serde_json::from_slice(&positive).unwrap();
        assert_eq!(baseline["result"]["isError"], false);
        assert!(baseline.to_string().contains("driftprobequartz"));
        let result = write_stdio_tool(&mut output, &host, read, &request, &json!(1));
        assert!(output.schema.is_none());
        if output.interrupt {
            result.unwrap();
            let reply: Value = serde_json::from_slice(&output.bytes).unwrap();
            let error = &reply["result"]["structuredContent"];
            assert_eq!(reply["result"]["isError"], true);
            assert_eq!(error["result"]["error"]["code"], "not_exposed");
            assert!(!reply.to_string().contains("driftprobequartz"));
        } else {
            assert!(result.is_err());
            assert_eq!(output.bytes, &positive[..1]);
        }
    }
}
