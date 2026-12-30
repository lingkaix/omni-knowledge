import type { EditorState, Text } from "@codemirror/state";
import { editor } from "./capabilities";
import type {
  KnowledgeListPage, KnowledgeRead, KnowledgeSearchPage, PageHistory, Projections, Reply, Saved,
} from "./client";

/** The mounted view borrows this state. A draft is never an authority to display a page. */
export interface Draft {
  base: KnowledgeRead;
  original: Text;
  newline: "\r\n" | "\n";
  state: EditorState;
  revision: number;
}

/** Retain the native request ID for the entire lifetime of the corresponding display. */
interface Lane<T> {
  id: string;
  path: string;
  value?: T;
  error?: string;
}

/** A worker from a prior document can still finish after a WebView reload on the same selection. */
function requestId() {
  return crypto.getRandomValues(new Uint32Array(4)).join("-");
}

/** One window, including authorized projections and drafts from previously selected libraries. */
export class WindowStore {
  private access = 0;
  private readonly drafts = new Map<string, Draft>();
  private libraryId?: string;
  root?: string;
  readonly folders = new Map<string, Lane<KnowledgeListPage>>();
  preview?: Lane<KnowledgeRead> & { history?: PageHistory; receipt?: Saved };
  result?: KnowledgeSearchPage;
  notice?: string;
  offline = false;
  composing = false;
  settings = false;
  mode = "system";

  /** The document supplies the edition-independent decoders, native transport and redraw. */
  constructor(
    private readonly decode: Projections,
    private readonly send: (message: Reply) => void,
    private readonly render: () => void,
  ) {}

  /** A missing transport is a window failure. An individual denied read is not. */
  post(message: Reply) {
    try {
      this.send(message);
    } catch {
      this.offline = true;
      this.render();
    }
  }

  /** Release a replaced worker or receipt, including an in-flight folder that was collapsed. */
  private release(lane: Lane<unknown>) {
    this.post({ op: "release", id: lane.id, access: this.access });
  }

  /** Toggle direct children. Collapsing a folder also retires its expanded descendants. */
  browse(path: string) {
    if (this.folders.has(path)) {
      for (const [key, lane] of this.folders) {
        if (key !== path && !key.startsWith(path + "/")) continue;
        this.folders.delete(key);
        this.release(lane);
      }
    } else {
      const id = requestId();
      this.folders.set(path, { path, id });
      this.post({ op: "browse", path, id, limit: 1000, access: this.access });
    }
    this.render();
  }

  /** Never reveal a retained draft until a new read settles for this exact navigation. */
  open(path: string) {
    if (this.offline || this.composing) return;
    if (this.preview) this.release(this.preview);
    this.settings = false;
    this.notice = undefined;
    const id = requestId();
    this.preview = { id, path };
    this.post({ op: "read", path, id, access: this.access });
    this.render();
  }

  /** Drop old deliveries together. Only an outstanding initial root browse may establish access. */
  receive(reply: Reply) {
    const { op, id, access, root, library_id: library } = reply;
    if (op === "picker" && typeof reply.problem === "string") {
      this.notice = reply.problem;
      this.render();
      return;
    }
    if (typeof access !== "number" || !Number.isSafeInteger(access) || access < 1 || access < this.access) return;
    if (op === "library" || op === "withdraw") {
      if (access === this.access) return;
      this.access = access;
      this.root = this.libraryId = undefined;
      this.preview = this.result = this.notice = undefined;
      this.folders.clear();
      this.composing = this.settings = false;
      this.browse("");
      return;
    }
    if (typeof id !== "string") return;
    const folder = Array.from(this.folders.values()).find((item) => item.id === id);
    const page = this.preview?.id === id ? this.preview : undefined;
    const lane = folder ?? page;
    if (!lane || lane.value || lane.error) return;
    if (this.access === 0 && folder?.path === "") this.access = access;
    if (access !== this.access) return;
    try {
      if (op === "error" && reply.code === "offline") this.offline = true;
      if (typeof root !== "string" || !root || typeof library !== "string" || !library) throw new Error();
      if (folder?.path === "" && op === "browse") {
        folder.value = this.decode.list(reply);
        this.root = root;
        this.libraryId = library;
      } else if (root !== this.root || library !== this.libraryId) {
        throw new Error();
      } else if (folder && op === "browse") {
        folder.value = this.decode.list(reply);
      } else if (page && op === "read") {
        page.value = this.decode.read(reply, page.path);
      } else throw new Error();
    } catch {
      lane.error = folder ? "This folder is unavailable." : "This page is unavailable.";
      this.release(lane);
    }
    this.render();
  }

  /** Form the identity only from the current permitted read, never a path or a prior grant. */
  private get draftKey() {
    const page = this.preview?.value;
    if (!editor || !page?.identity?.editable || !page.facts?.eligible || page.historical) return;
    return JSON.stringify([this.root, page.identity.library, page.identity.page]);
  }

  /** Only an authorized read in the editor edition can offer Edit. */
  get canEdit() {
    return this.draftKey !== undefined;
  }

  /** Expose only the authorized page's draft. */
  get draft() {
    const key = this.draftKey;
    return key ? this.drafts.get(key) : undefined;
  }

  /** A retained draft must not disclose its path, title or library. */
  get kept() {
    const current = this.draft;
    return Array.from(this.drafts.values()).some((draft) => draft !== current && !draft.state.doc.eq(draft.original));
  }

  /** Capture the accepted base and preserve CRLF only when every delimiter is CRLF. */
  edit() {
    const key = this.draftKey;
    const base = this.preview?.value;
    if (!editor || !key || !base || base.body === null || this.drafts.has(key)) return;
    const state = editor.create(base.body);
    const newline = /\r\n/.test(base.body) && !/\r(?!\n)|(?<!\r)\n/.test(base.body) ? "\r\n" : "\n";
    this.drafts.set(key, { base, original: state.doc, newline, state, revision: 0 });
    this.render();
  }

  /** Retain selection and history even if the document did not change. */
  update(draft: Draft, next: EditorState) {
    const changed = draft.state.doc !== next.doc;
    draft.state = next;
    if (!changed) return;
    draft.revision++;
    this.reportDrafts();
  }

  /** Cancel a clean edit or explicitly discard the current draft, including its undo. */
  discard() {
    const key = this.draftKey;
    if (!key || this.composing) return;
    this.drafts.delete(key);
    this.reportDrafts();
  }

  /** The native close warning covers all roots, not only the attached editor. */
  private reportDrafts() {
    const dirty = Array.from(this.drafts.values()).some((draft) => !draft.state.doc.eq(draft.original));
    this.post({ op: "draft", dirty });
    this.render();
  }

  /** Show a fixed local action failure, not a connection failure. */
  message(text: string) {
    this.notice = text;
    this.render();
  }

  /** Let the native picker respect composition in any mounted field. */
  composition(active: boolean) {
    this.composing = active;
    this.post({ op: "composition", active });
  }

  /** Toggle Settings without detaching the mounted input. */
  showSettings(visible: boolean) {
    this.settings = visible;
    this.render();
  }

  /** Apply one appearance choice to the native window and its document. */
  appearance(mode: string) {
    this.mode = mode;
    document.documentElement.dataset.scheme = mode;
    this.post({ op: "appearance", mode });
    this.render();
  }
}
