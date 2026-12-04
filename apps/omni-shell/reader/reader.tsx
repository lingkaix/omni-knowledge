import { createRoot } from "react-dom/client";
import { KnowledgeBrowser } from "./KnowledgeBrowser";
import { allowEdit } from "./capabilities";
import { restoreLineEndings } from "./lineEndings";
import type { KnowledgeClient, KnowledgeNode, KnowledgeRead } from "./client";

interface Bridge {
  postMessage: (data: string) => void;
}

function bridge(): Bridge {
  const host = window as unknown as { nsh?: Bridge };
  if (!host.nsh) throw new Error("no bridge");
  return host.nsh;
}

let nextId = 1;

function call(message: Record<string, unknown>): Promise<Record<string, unknown>> {
  const id = `r${nextId++}`;
  const body = JSON.stringify({ ...message, id });
  const host = window as unknown as {
    omniAwait?: (id: string, done: (data: string) => void) => void;
  };
  return new Promise((resolve, reject) => {
    const timer = window.setTimeout(() => reject(new Error("timeout")), 20000);
    if (!host.omniAwait) {
      window.clearTimeout(timer);
      reject(new Error("no bridge"));
      return;
    }
    host.omniAwait(id, (data) => {
      window.clearTimeout(timer);
      let value: Record<string, unknown>;
      try {
        value = JSON.parse(data) as Record<string, unknown>;
      } catch {
        reject(new Error("invalid"));
        return;
      }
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
      window.clearTimeout(timer);
      reject(error);
    }
  });
}

function node(path: string): KnowledgeNode {
  return {
    id: path,
    parentId: null,
    title: path,
    kind: "file",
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
  if (entry.kind === "governed") return history;
  if (entry.kind !== "original" && entry.kind !== "ungoverned") return false;
  return entry.path !== textRoot && !entry.path.startsWith(`${textRoot}/`);
}

const pages = new Map<string, { libraryId: string; pageId: string; bytes: string }>();

function acceptedRevision(version: string): boolean {
  return /^[0-9a-f]{40}$/.test(version);
}

const client: KnowledgeClient = {
  async list() {
    const reply = await call({ op: "browse", path: "", limit: 1000 });
    const textRoot = typeof reply.text_root === "string" ? reply.text_root : "pages";
    const history = reply.history === true;
    const entries = Array.isArray(reply.entries) ? reply.entries : [];
    return {
      nodes: entries
        .filter((entry) =>
          listed(entry as { path?: unknown; kind?: unknown }, textRoot, history),
        )
        .map((entry) => node((entry as { path: string }).path)),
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
      pages.set(id, {
        libraryId: reply.library_id,
        pageId: reply.page_id,
        bytes: reply.text,
      });
      return { node: node(id), body: reply.text, version: reply.version };
    }
    return { node: node(id), body: reply.text, version: "0" };
  },
  async search(query: string) {
    const reply = await call({ op: "search", query });
    const hits = Array.isArray(reply.hits) ? reply.hits : [];
    return {
      nodes: hits
        .filter((hit) => typeof (hit as { path?: unknown }).path === "string")
        .map((hit) => {
          const item = hit as { path: string; text?: unknown };
          return {
            node: node(item.path),
            snippet: typeof item.text === "string" ? item.text : "",
          };
        }),
      nextCursor: null,
    };
  },
  async saveText(id: string, body: string, expectedVersion: string) {
    if (!allowEdit) throw new Error("hidden");
    const page = pages.get(id);
    if (!page || !acceptedRevision(expectedVersion)) throw new Error("hidden");
    const exact = restoreLineEndings(page.bytes, body);
    const reply = await call({
      op: "saveText",
      library_id: page.libraryId,
      page_id: page.pageId,
      expected_version: expectedVersion,
      body: exact,
    });
    if (typeof reply.version !== "string") throw new Error("invalid");
    page.bytes = exact;
    return { version: reply.version };
  },
  async importFile() {
    throw new Error("hidden");
  },
};

export function mount(root: HTMLElement) {
  createRoot(root).render(<KnowledgeBrowser client={client} parentId={null} />);
}

const host = document.getElementById("knowledge-ui");
if (host) mount(host);
