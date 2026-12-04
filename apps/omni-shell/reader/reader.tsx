import { createRoot } from "react-dom/client";
import { KnowledgeBrowser } from "./KnowledgeBrowser";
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
  return new Promise((resolve, reject) => {
    const timer = window.setTimeout(() => {
      window.removeEventListener("message", onMessage);
      reject(new Error("timeout"));
    }, 20000);
    function onMessage(event: MessageEvent) {
      if (typeof event.data !== "string") return;
      let value: Record<string, unknown>;
      try {
        value = JSON.parse(event.data) as Record<string, unknown>;
      } catch {
        return;
      }
      if (value.id !== id) return;
      window.removeEventListener("message", onMessage);
      window.clearTimeout(timer);
      if (value.op === "error") reject(new Error(String(value.code ?? "error")));
      else resolve(value);
    }
    window.addEventListener("message", onMessage);
    try {
      bridge().postMessage(body);
    } catch (error) {
      window.removeEventListener("message", onMessage);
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

function listed(entry: { path?: unknown; kind?: unknown }, textRoot: string): boolean {
  if (typeof entry.path !== "string" || typeof entry.kind !== "string") return false;
  if (entry.kind !== "original" && entry.kind !== "ungoverned") return false;
  return entry.path !== textRoot && !entry.path.startsWith(`${textRoot}/`);
}

const client: KnowledgeClient = {
  async list() {
    const reply = await call({ op: "browse", path: "", limit: 1000 });
    const textRoot = typeof reply.text_root === "string" ? reply.text_root : "pages";
    const entries = Array.isArray(reply.entries) ? reply.entries : [];
    return {
      nodes: entries
        .filter((entry) => listed(entry as { path?: unknown; kind?: unknown }, textRoot))
        .map((entry) => node((entry as { path: string }).path)),
      nextCursor: null,
    };
  },
  async read(id: string): Promise<KnowledgeRead> {
    const reply = await call({ op: "read", path: id });
    if (reply.label !== "ungoverned_source" || typeof reply.text !== "string") {
      throw new Error("hidden");
    }
    return { node: node(id), body: reply.text, version: "0" };
  },
  async search(query: string) {
    const reply = await call({ op: "filter", grep: query, tags: [] });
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
  async saveText() {
    throw new Error("hidden");
  },
  async importFile() {
    throw new Error("hidden");
  },
};

export function mount(root: HTMLElement) {
  createRoot(root).render(<KnowledgeBrowser client={client} parentId={null} />);
}
