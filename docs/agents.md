# Agent Operations

The CLI and stdio MCP server share the Rust library used by the desktop interface.
Search returns evidence and source locations; it does not synthesize answers or approve source claims.

## Configure A Client

A generic MCP client entry is:

```json
{
  "mcpServers": {
    "omni-knowledge": {
      "command": "/absolute/path/to/omni-knowledge/target/release/omni",
      "args": ["--root", "/absolute/path/to/library", "serve-mcp"]
    }
  }
}
```

Use the client's supported configuration location; this project does not modify client settings automatically.
The server supports newline-delimited JSON-RPC over stdio and the MCP 2024-11-05 tool subset.
See the primary [transport](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) and [lifecycle](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle) specifications.
No HTTP listener or remote account is required.

## Direct Stdio Knowledge Tools

Run `omni --root LIBRARY serve --stdio` for the direct MCP 2025-11-25 face.
Read `InitializeResult.instructions` and discover the current tools with `tools/list`.
Select one `library_id` from `library_list`. Use `knowledge_notebook-list` to list its accepted active pages or `knowledge_retrieval` with one library in `query` to search them.
For [scoped guidance](specs/search.md#scoped-guidance), call `knowledge_rules` with `{"library_id":"example","paths":["src/a/new.rs"],"role":"builder","type":"repair","phase":"derive"}`. Use `apply` to include matching examples.
Pass `library_id`, `page_id` and the returned `notebook_revision` as `revision` to `knowledge_notebook-read` for each omitted body. Verify its digest. Repeat the scoped call after compaction, a scope change or a new publication.
`knowledge_proposal-draft` is unavailable here. Use `omni propose` only with authorization.

Use `catalog_skill-list` to find the installed KM Skill.
Pass its ID and exact tree digest with `path: "SKILL.md"` to `catalog_skill-content-read` and decode `contentBase64`.

For ENG-CAPTURE-1204, show a decision summary to the user and let them veto it before requesting registration.
Use `knowledge_source-register` with the selected library ID, title, and summary.
The local owner can confirm the specific summary on the controlling terminal.
The tool returns the raw source and its digest when registration completes.
See [direct stdio operations](specs/service.md#direct-stdio-knowledge-and-skills) for the scope of the capability.

## Workflow

1. Read the generated library `AGENTS.md` and navigation.
2. Import sources or create authored concepts without changing raw originals.
3. Set exact tags and descriptions for sources that need metadata context.
4. Reconcile the index after source edits.
5. Search for candidates, then read original or extracted evidence.
6. Write synthesis with source links and update navigation and history.

If search reports unindexed bytes, the prefix set by `index_text_limit` can hide later entries; raise `max_bytes` for the listed extensions in `omni-knowledge.json` and run `omni index` again.
The maximum is 8 MiB (8,388,608 bytes) per file, so split larger logs into smaller files if you need every entry searchable.

The `list` tool returns compact metadata without document bodies.
The legacy `list` and `status` tools use the same published index selection as their CLI commands.
If a CLI list stops during the scan, it closes the JSON array of rows already emitted and returns a nonzero exit status.
The retained MCP `read` operation uses the indexed source projection, so it requires an included source.
Use an authorized direct file read for an original outside the corpus.
The `read` tool uses the normal 8 MiB extraction ceiling and bounds returned text to 128 KiB on a valid UTF-8 boundary.
It reports truncation and extraction coverage explicitly.
Read larger originals through the agent's file tools after using the returned path.
Use `index` with `embeddings: true` only when the local provider is running.
A failed provider is an error, not evidence of an empty corpus.
JSON output on the CLI is equivalent evidence for agents without MCP support.
CLI and MCP search keep a single mode and required-tag filters; repeated tags require every complete value, ignoring case by default.
The CLI's explicit `--case-sensitive` flag also makes tag filters case-sensitive.
The desktop's method chips instead treat comma-separated keywords, including tag values, as alternatives through any enabled method.
