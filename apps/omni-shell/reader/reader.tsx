import { createRoot } from "react-dom/client";
import { useEffect, useState } from "react";
import { KnowledgeBrowser } from "./KnowledgeBrowser";
import { allowEdit, allowImport } from "./capabilities";
import type {
  KnowledgeClient,
  KnowledgeNode,
  KnowledgePageFacts,
  KnowledgeRead,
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
const pendingCalls = new Map<string, () => void>();
const pages = new Map<string, { libraryId: string; pageId: string; eligible: boolean }>();

type RootListener = (rootId: string) => void;
let rootListener: RootListener | null = null;

/** Reject every pre-boundary request and forget page identities from the prior root. */
function crossRootBoundary(rootId: string) {
  rootGeneration.current += 1;
  for (const cancel of pendingCalls.values()) cancel();
  pendingCalls.clear();
  pages.clear();
  if (rootListener) rootListener(rootId);
}

/** Apply an explicit host boundary, even when it arrives before the first bridge reply. */
function noteRootBoundary(rootId: string) {
  if (rootId === "" || currentRoot === rootId) return;
  currentRoot = rootId;
  crossRootBoundary(rootId);
}

/** Adopt the initial root; after that only an explicit library message may cross roots. */
function observeRoot(rootId: string) {
  if (rootId === "" || currentRoot !== null) return;
  currentRoot = rootId;
  crossRootBoundary(rootId);
}

window.addEventListener("message", (event) => {
  if (typeof event.data !== "string") return;
  try {
    const value = JSON.parse(event.data) as { op?: unknown; root?: unknown };
    if (value.op === "library" && typeof value.root === "string") noteRootBoundary(value.root);
  } catch {
    // A non-JSON host message is not a root boundary.
  }
});

function call(message: Record<string, unknown>): Promise<Record<string, unknown>> {
  const id = `r${nextId++}`;
  const body = JSON.stringify({ ...message, id });
  const generation = rootGeneration.current;
  const host = window as unknown as {
    omniAwait?: (id: string, done: (data: string) => void) => void;
  };
  return new Promise((resolve, reject) => {
    let settled = false;
    const timer = window.setTimeout(() => {
      pendingCalls.delete(id);
      settled = true;
      reject(new Error("timeout"));
    }, 20000);
    const cancel = () => {
      if (settled) return;
      settled = true;
      window.clearTimeout(timer);
      reject(new Error("root-changed"));
    };
    pendingCalls.set(id, cancel);
    if (!host.omniAwait) {
      pendingCalls.delete(id);
      window.clearTimeout(timer);
      settled = true;
      reject(new Error("no bridge"));
      return;
    }
    host.omniAwait(id, (data) => {
      if (settled) return;
      pendingCalls.delete(id);
      window.clearTimeout(timer);
      let value: Record<string, unknown>;
      try {
        value = JSON.parse(data) as Record<string, unknown>;
      } catch {
        settled = true;
        reject(new Error("invalid"));
        return;
      }
      if (typeof value.root === "string") observeRoot(value.root);
      if (settled || generation !== rootGeneration.current) {
        cancel();
        return;
      }
      settled = true;
      if (value.op === "error") {
        if (
          value.kind === "version-conflict" &&
          typeof value.currentVersion === "string"
        ) {
          reject({ kind: "version-conflict", currentVersion: value.currentVersion });
          return;
        }
        reject(new Error(String(value.code ?? "error")));
      } else resolve(value);
    });
    try {
      bridge().postMessage(body);
    } catch (error) {
      pendingCalls.delete(id);
      window.clearTimeout(timer);
      settled = true;
      reject(error);
    }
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

function listed(
  entry: { path?: unknown; kind?: unknown },
  textRoot: string,
  history: boolean,
): boolean {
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
  return Array.isArray(value) && value.every((item) => typeof item === "string")
    ? (value as string[])
    : null;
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

const client: KnowledgeClient = {
  async list(parentId: string | null) {
    const reply = await call({ op: "browse", path: parentId ?? "", limit: 1000 });
    const textRoot = typeof reply.text_root === "string" ? reply.text_root : "pages";
    const history = reply.history === true;
    const entries = Array.isArray(reply.entries) ? reply.entries : [];
    return {
      nodes: entries
        .filter((entry) =>
          listed(entry as { path?: unknown; kind?: unknown }, textRoot, history),
        )
        .map((entry) => {
          const item = entry as { path: string; kind: string };
          return node(
            item.path,
            item.kind === "directory" ? "folder" : item.kind === "governed" ? "page" : "file",
          );
        }),
      nextCursor: null,
    };
  },
  async read(id: string): Promise<KnowledgeRead> {
    const reply = await call({ op: "read", path: id });
    if (
      (reply.label !== "ungoverned_source" && reply.label !== "accepted") ||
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
      if (facts.eligible) {
        pages.set(id, {
          libraryId: reply.library_id,
          pageId: reply.page_id,
          eligible: true,
        });
      } else {
        pages.delete(id);
      }
      return {
        node: node(id),
        body: reply.text,
        version: reply.version,
        label: reply.label,
        facts,
      };
    }
    if (reply.label !== "ungoverned_source" || reply.facts !== undefined) {
      throw new Error("invalid");
    }
    return { node: node(id), body: reply.text, version: "0", label: reply.label };
  },
  async search(query: string) {
    const reply = await call({ op: "search", query });
    const hits = Array.isArray(reply.hits) ? reply.hits : [];
    return {
      nodes: hits
        .filter((hit) => typeof (hit as { path?: unknown }).path === "string")
        .map((hit) => {
          const item = hit as { path: string; text?: unknown };
          const result = node(item.path);
          result.title = item.path;
          return {
            node: result,
            snippet: typeof item.text === "string" ? item.text : "",
          };
        }),
      nextCursor: null,
    };
  },
  async saveText(id: string, body: string, expectedVersion: string) {
    if (!allowEdit) throw new Error("hidden");
    const page = pages.get(id);
    if (!page || !page.eligible || !acceptedRevision(expectedVersion)) throw new Error("hidden");
    const reply = await call({
      op: "saveText",
      library_id: page.libraryId,
      page_id: page.pageId,
      expected_version: expectedVersion,
      body,
    });
    if (typeof reply.version !== "string") throw new Error("invalid");
    return { version: reply.version };
  },
  async importFile(_parentId: string | null, file: Blob) {
    if (!allowImport) throw new Error("hidden");
    const named = file as Blob & { name?: unknown };
    const name = typeof named.name === "string" ? named.name : "imported-file";
    const bytes = new Uint8Array(await file.arrayBuffer());
    let encoded = "";
    for (const byte of bytes) encoded += byte.toString(16).padStart(2, "0");
    const reply = await call({ op: "import", name, bytes_hex: encoded });
    if (typeof reply.path !== "string") throw new Error("invalid");
    return node(reply.path);
  },
};

/** Browser whose host adapter marks the current library boundary. */
function OmniKnowledgeBrowser() {
  const [rootId, setRootId] = useState<string | null>(currentRoot);
  useEffect(() => {
    rootListener = setRootId;
    return () => {
      if (rootListener === setRootId) rootListener = null;
    };
  }, []);
  return (
    <KnowledgeBrowser
      client={client}
      parentId={null}
      rootId={rootId}
      rootGeneration={rootGeneration}
    />
  );
}

export function mount(root: HTMLElement) {
  createRoot(root).render(<OmniKnowledgeBrowser />);
}

const host = document.getElementById("knowledge-ui");
if (host) mount(host);
