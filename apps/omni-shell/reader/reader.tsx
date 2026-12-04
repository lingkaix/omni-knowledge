import { createRoot } from "react-dom/client";
import { KnowledgeBrowser } from "./KnowledgeBrowser";
import type { KnowledgeClient } from "./client";

const client: KnowledgeClient = {
  async list() {
    return { nodes: [], nextCursor: null };
  },
  async read(id: string) {
    return {
      node: {
        id,
        parentId: null,
        title: id,
        kind: "page",
        mediaType: "text/markdown",
        updatedAt: null,
      },
      body: null,
      version: "0",
    };
  },
  async search() {
    return { nodes: [], nextCursor: null };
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
