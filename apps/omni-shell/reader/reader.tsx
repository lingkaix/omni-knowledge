import { createRoot } from "react-dom/client";
import { useLayoutEffect, useState } from "react";
import { KnowledgeBrowser } from "./KnowledgeBrowser";
import { allowEdit, allowImport } from "./capabilities";
import type {
  KnowledgeClient,
  KnowledgeNode,
  KnowledgePageFacts,
  KnowledgeRead,
  PageHistory,
  Saved,
} from "./client";

interface Bridge {
  postMessage: (data: string) => void;
}

function bridge(): Bridge {
  const host = window as unknown as { nsh?: Bridge };
  if (!host.nsh) throw new Error("no bridge");
  return host.nsh;
}

let nextId = 1;
const rootGeneration = { current: 0 };
let currentRoot: string | null = null;
/** A JSON reply is only accepted for an outstanding ID and the same root. */
type Reply = Record<string, unknown>;
const pendingCalls = new Map<string, (value: Reply) => void>();
let staged: { id: string; start: (reply: Promise<Saved>) => void } | null = null;
let notice: ((op: string, text?: string) => void) | undefined;

/** Post a control or start one typed native request. */
function post(value: Reply) {
  try {
    bridge().postMessage(JSON.stringify(value));
  } catch {
    notice?.("offline");
    if (typeof value.id === "string") pendingCalls.get(value.id)?.({ op: "error", code: "offline" });
  }
}

/** An explicit root boundary settles old requests before any other event can use them. */
window.addEventListener("message", (event) => {
  if (typeof event.data !== "string") return;
  let value: Reply;
  try {
    value = JSON.parse(event.data);
  } catch {
    return;
  }
  if (!value || typeof value !== "object") return;
  const { op, id, root } = value;
  if (op === "library" && typeof root === "string" && root && currentRoot !== root) {
    currentRoot = root;
    rootGeneration.current++;
    staged = null;
    for (const settle of pendingCalls.values()) settle({ op: "error", code: "root-changed" });
    notice?.("library", root);
  } else if (op === "picker" && typeof value.problem === "string") {
    notice?.("picker", value.problem);
  } else if (op === "compare") {
    notice?.("compare");
  } else if (typeof id === "string") {
    if (op === "saving" && staged?.id === id) {
      const { start } = staged;
      staged = null;
      start(
        call({ op: "saveText" }, id).then((reply) => {
          if (
            typeof reply.version !== "string" ||
            !acceptedRevision(reply.version) ||
            typeof reply.changed !== "boolean"
          )
            throw new Error("indeterminate");
          const marks = reply.automatic_marks;
          const fields = new Set(["generated.by", "generated.at", "x-openkit-review-state"]);
          if (
            typeof reply.content_digest !== "string" ||
            !Array.isArray(marks) ||
            marks.length > 3 ||
            marks.some(
              (mark) =>
                !fields.delete(mark?.field) ||
                typeof mark.submitted !== "string" ||
                typeof mark.saved !== "string" ||
                mark.submitted === mark.saved,
            )
          )
            throw new Error("indeterminate");
          return { version: reply.version, changed: reply.changed, digest: reply.content_digest, marks };
        }),
      );
    } else pendingCalls.get(id)?.(value);
  }
});

/** Settle once on reply, disconnect, timeout or root change. A staged ID never sends a write. */
function call(message: Reply, stagedId?: string): Promise<Reply> {
  const id = stagedId ?? `r${nextId++}`;
  return new Promise((resolve, reject) => {
    const timeout = () => {
      pendingCalls.delete(id);
      notice?.("offline");
      reject(new Error(stagedId || message.op === "chooseImport" ? "indeterminate" : "timeout"));
    };
    // Refresh has a 60-second native work budget. File selection is untimed.
    let timer = window.setTimeout(timeout, message.op === "refresh" ? 80000 : 20000);
    pendingCalls.set(id, (value) => {
      window.clearTimeout(timer);
      if (message.op === "chooseImport") {
        if (value.op === "choosing") return;
        if (value.op === "importing") {
          timer = window.setTimeout(timeout, 20000);
          return;
        }
      }
      pendingCalls.delete(id);
      if (
        ["read", "browse", "search"].includes(String(value.op)) &&
        (typeof value.root !== "string" || !value.root)
      )
        return reject(new Error("invalid"));
      if (typeof value.root === "string" && value.root !== "") {
        if (currentRoot === null) {
          currentRoot = value.root;
          notice?.("initial", currentRoot);
        } else if (value.root !== currentRoot) return reject(new Error("root-changed"));
      }
      if (value.op === "error") {
        if (
          value.kind === "version-conflict" &&
          typeof value.currentVersion === "string" &&
          acceptedRevision(value.currentVersion)
        )
          return reject(value);
        return reject(new Error(String(value.code ?? "error")));
      }
      if (value.op !== message.op && !(message.op === "chooseImport" && value.op === "import"))
        return reject(new Error("invalid"));
      resolve(value);
    });
    if (!stagedId) post({ ...message, id });
  });
}

function parent(path: string): string | null {
  const at = path.lastIndexOf("/");
  return at < 0 ? null : path.slice(0, at);
}

function title(path: string): string {
  const at = path.lastIndexOf("/");
  return at < 0 ? path : path.slice(at + 1);
}

function node(path: string, kind: KnowledgeNode["kind"] = "file"): KnowledgeNode {
  return {
    id: path,
    parentId: parent(path),
    title: title(path),
    kind,
    mediaType: path.endsWith(".md") ? "text/markdown" : "text/plain",
    updatedAt: null,
  };
}

/** Admit governed entries only through the verified notebook listing for this root. */
function listed(entry: { path?: unknown; kind?: unknown }, textRoot: string, history: boolean): boolean {
  if (typeof entry.path !== "string" || typeof entry.kind !== "string") return false;
  if (entry.kind === "directory") return true;
  if (entry.kind === "governed") return history;
  if (entry.kind !== "original" && entry.kind !== "ungoverned") return false;
  return entry.path !== textRoot && !entry.path.startsWith(`${textRoot}/`);
}

function acceptedRevision(version: string): boolean {
  return /^[0-9a-f]{40}$/.test(version);
}

/** Return a string array or null when the transport shape is wrong. */
function stringList(value: unknown): string[] | null {
  return Array.isArray(value) && value.every((item) => typeof item === "string") ? (value as string[]) : null;
}

/** Preserve an optional string; null marks malformed transport evidence. */
function optionalString(value: unknown): string | undefined | null {
  return value === undefined || typeof value === "string" ? value : null;
}

/** Preserve an optional boolean; null marks malformed transport evidence. */
function optionalBoolean(value: unknown): boolean | undefined | null {
  return value === undefined || typeof value === "boolean" ? value : null;
}

/** Validate the exact facts object instead of inventing fallback lifecycle values. */
function pageFacts(value: unknown): KnowledgePageFacts {
  if (typeof value !== "object" || value === null) throw new Error("invalid");
  const fact = value as Record<string, unknown>;
  const required = [
    "type",
    "title",
    "openkit_status",
    "status",
    "review_state",
    "sensitivity",
    "freshness",
    "validity",
  ];
  if (required.some((key) => typeof fact[key] !== "string")) throw new Error("invalid");
  const supersedes = stringList(fact.supersedes);
  const supersededBy = stringList(fact.superseded_by);
  const staleAfter = optionalString(fact.stale_after);
  const validUntilEvent = optionalString(fact.valid_until_event);
  const reviewBy = optionalString(fact.review_by);
  const staleAfterExpired = optionalBoolean(fact.stale_after_expired);
  const eventFired = optionalBoolean(fact.event_fired);
  const staleReview = optionalBoolean(fact.stale_review);
  if (
    !supersedes ||
    !supersededBy ||
    staleAfter === null ||
    validUntilEvent === null ||
    reviewBy === null ||
    staleAfterExpired === null ||
    eventFired === null ||
    staleReview === null ||
    typeof fact.eligible !== "boolean"
  ) {
    throw new Error("invalid");
  }
  return {
    type: fact.type as string,
    title: fact.title as string,
    openkitStatus: fact.openkit_status as string,
    status: fact.status as string,
    reviewState: fact.review_state as string,
    sensitivity: fact.sensitivity as string,
    freshness: fact.freshness as string,
    validity: fact.validity as string,
    staleAfter,
    staleAfterExpired,
    validUntilEvent,
    eventFired,
    reviewBy,
    staleReview,
    supersedes,
    supersededBy,
    eligible: fact.eligible,
  };
}

/** Only original coordinates can be used to navigate the authored text. */
function passage(item: { snippet: string; keyword?: string; locator: Record<string, unknown> }) {
  const { snippet, keyword, locator } = item;
  if (typeof snippet !== "string" || !locator || typeof locator.type !== "string") throw new Error("invalid");
  const line = locator.type === "original_lines" ? Number(locator.start_line) : undefined;
  const endLine = line ? Number(locator.end_line) : undefined;
  const location = line
    ? "Line " + line + (line === endLine ? "" : "–" + endLine)
    : locator.type === "unlocated"
      ? "Metadata"
      : locator.type.replaceAll("_", " ");
  return { snippet, keyword, line, endLine, location };
}

/** Project the selected library's native replies. Reject incompatible shapes before display. */
const client: KnowledgeClient = {
  /** Load direct children. A refused page must not look like an empty folder. */
  async list(parentId: string | null) {
    const reply = await call({ op: "browse", path: parentId ?? "", limit: 1000 });
    const textRoot = typeof reply.text_root === "string" ? reply.text_root : "pages";
    const history = reply.history === true;
    if (!Array.isArray(reply.entries)) throw new Error("invalid");
    const entries = reply.entries;
    return {
      nodes: entries
        .filter((entry) => listed(entry as { path?: unknown; kind?: unknown }, textRoot, history))
        .map((entry) => {
          const item = entry as { path: string; kind: string };
          return node(
            item.path,
            item.kind === "directory" ? "folder" : item.kind === "governed" ? "page" : "file",
          );
        }),
      nextCursor: null,
      textRoot,
      governed: history,
    };
  },
  /** Preserve facts and identity from the same exact revision as the returned text. */
  async read(id: string, revision?: string): Promise<KnowledgeRead> {
    const reply = await call({ op: "read", path: id, revision });
    if (
      (reply.label !== "ungoverned_source" && reply.label !== "accepted") ||
      (revision !== undefined && reply.version !== revision) ||
      reply.path !== id ||
      typeof reply.id !== "string" ||
      typeof reply.text !== "string"
    ) {
      throw new Error("hidden");
    }
    if (
      reply.label === "accepted" &&
      typeof reply.version === "string" &&
      acceptedRevision(reply.version) &&
      typeof reply.page_id === "string" &&
      typeof reply.library_id === "string"
    ) {
      if (typeof reply.facts !== "object" || reply.facts === null) throw new Error("invalid");
      const facts = pageFacts(reply.facts);
      return {
        node: node(id, "page"),
        historical: revision !== undefined,
        identity: {
          readId: reply.id,
          library: reply.library_id,
          page: reply.page_id,
          editable:
            reply.editable === true &&
            reply.truncated === false &&
            reply.text_root === "pages" &&
            id === `pages/${reply.page_id}.md` &&
            !/(^|\/)(index|log)\.md$/.test(id),
        },
        truncated: reply.truncated !== false,
        body: reply.text,
        version: reply.version,
        label: reply.label,
        facts,
      };
    }
    if (reply.label !== "ungoverned_source" || reply.facts !== undefined) {
      throw new Error("invalid");
    }
    return {
      node: node(id),
      body: reply.text,
      truncated: reply.truncated === true,
      version: "0",
      label: reply.label,
    };
  },
  /** Return the applied selection and the matching native evidence in ranked order. */
  async search(query) {
    const reply = await call({ op: "search", ...query });
    if (
      !Array.isArray(reply.hits) ||
      !Array.isArray(reply.coverage) ||
      !reply.coverage[0] ||
      typeof reply.limit !== "number"
    )
      throw new Error("invalid");
    const extent = reply.coverage[0];
    const partial =
      extent.enumeration !== "complete" || !!extent.stopped_reason || reply.limit_reached === true;
    return {
      applied: query,
      partial,
      limit: reply.limit,
      generation: typeof reply.generation === "string" ? reply.generation : undefined,
      coverage: [
        extent.enumeration,
        extent.result_extent,
        extent.stopped_reason,
        reply.limit_reached ? "Limit reached" : "",
      ]
        .filter(Boolean)
        .join(" · "),
      nodes: reply.hits.map((hit) => {
        if (typeof hit?.path !== "string" || !Array.isArray(hit.evidence)) throw new Error("invalid");
        const entry = node(hit.path, hit.source === false ? "page" : "file");
        if (typeof hit.title === "string" && hit.title) entry.title = hit.title;
        return {
          node: entry,
          availability: typeof hit.availability === "string" ? hit.availability : undefined,
          locations: typeof hit.locations === "number" ? hit.locations : undefined,
          version: typeof hit.version === "string" ? hit.version : undefined,
          passages: hit.evidence.map(passage),
        };
      }),
    };
  },
  /** Admit only redacted commit metadata for the requested path. */
  async history(path) {
    const reply = await call({ op: "history", path });
    const { status, entries } = reply;
    if (
      reply.path !== path ||
      !Array.isArray(entries) ||
      !["ok", "absent", "denied", "failed", "invalid"].includes(String(status))
    )
      throw new Error("invalid");
    return {
      status: status as PageHistory["status"],
      entries: entries.map((row) => {
        const paths = stringList(row.paths);
        if (
          !paths ||
          typeof row.commit !== "string" ||
          !acceptedRevision(row.commit) ||
          !Number.isFinite(row.time)
        )
          throw new Error("invalid");
        return { commit: row.commit, time: row.time, paths };
      }),
    };
  },
  /** Require an explicit lexical-only completion or partial outcome. */
  async refresh() {
    const reply = await call({ op: "refresh" });
    if (
      reply.error ||
      reply.embeddings !== false ||
      typeof reply.complete !== "boolean" ||
      typeof reply.files !== "number"
    )
      throw new Error("refresh");
    return { complete: reply.complete, files: reply.files };
  },
  /** Replace or disarm the pending candidate. Only a native action starts settlement. */
  saveText(read, body, dirty, start) {
    if (!allowEdit) return;
    staged = null;
    const identity = read?.identity;
    if (!read || !identity?.editable || !read.facts?.eligible || read.truncated || body === null) {
      post({ op: "draft", command: null, dirty });
      return;
    }
    const id = `d${nextId++}`;
    staged = { id, start };
    post({
      op: "draft",
      id,
      dirty,
      root: currentRoot,
      readId: identity.readId,
      path: read.node.id,
      command: {
        op: "saveText",
        library_id: identity.library,
        page_id: identity.page,
        expected_version: read.version,
        body,
      },
    });
  },
  /** The native picker chooses the original and returns its actual destination. */
  async importFile() {
    if (!allowImport) throw new Error("hidden");
    const reply = await call({ op: "chooseImport" });
    if (typeof reply.path !== "string" || !reply.path.startsWith("raw/") || typeof reply.bytes !== "number")
      throw new Error("indeterminate");
    return { node: node(reply.path), bytes: reply.bytes };
  },
  /** Request a folder choice. Only the native reply selects another library. */
  chooseLibrary() {
    post({ op: "chooseLibrary" });
  },
  /** Match the window chrome to the selected scheme. */
  appearance(mode) {
    post({ op: "appearance", mode });
  },
  /** Suppress publication while the input method controls provisional text. */
  composition(active) {
    if (active) staged = null;
    post({ op: "composition", active });
  },
  /** Hand an explicitly selected web link to the system browser. */
  external(url) {
    post({ op: "external", url });
  },
};

/** Keep host notices outside the per-root browser so stale content disappears together. */
function OmniKnowledgeBrowser() {
  const [boundary, setBoundary] = useState({ rootId: currentRoot, generation: rootGeneration.current });
  const [problem, setProblem] = useState("");
  const [offline, setOffline] = useState(false);
  const [compare, setCompare] = useState(0);
  useLayoutEffect(() => {
    notice = (op, value) => {
      if (op === "picker" && value) setProblem(value);
      if (op === "compare") setCompare((n) => n + 1);
      if (op === "offline") setOffline(true);
      if (op === "initial" || op === "library") {
        setProblem("");
        setOffline(false);
        setBoundary({ rootId: currentRoot, generation: rootGeneration.current });
      }
    };
    setBoundary({ rootId: currentRoot, generation: rootGeneration.current });
    return () => {
      notice = undefined;
    };
  }, []);
  return (
    <>
      {problem && (
        <div role="alert">
          {problem} <button onClick={() => setProblem("")}>Dismiss</button>
        </div>
      )}
      {offline && (
        <div role="alert">
          Disconnected. Previous content may be stale.
          <button
            onClick={() => {
              void client.list(null).then(
                () => setOffline(false),
                () => setOffline(true),
              );
            }}
          >
            Reconnect
          </button>
        </div>
      )}
      <KnowledgeBrowser
        client={client}
        rootId={boundary.rootId}
        rootGeneration={rootGeneration}
        offline={offline}
        compareRequest={compare}
      />
    </>
  );
}

const host = document.getElementById("knowledge-ui");
if (host) {
  createRoot(host).render(<OmniKnowledgeBrowser />);
  if (host.hasAttribute("data-proof"))
    void call({ op: "read", path: "raw/hello.md" }).then(
      (reply) => {
        if (reply.label === "ungoverned_source") post({ op: "seen", text: JSON.stringify(reply) });
      },
      () => {},
    );
}
