/** Folder, notebook page, or imported file. Mounts in omni are folders. */
export type KnowledgeNodeKind = "folder" | "page" | "file";

/** One browsable node. `parentId` is null at the root of a library. */
export interface KnowledgeNode {
  id: string;
  parentId: string | null;
  title: string;
  kind: KnowledgeNodeKind;
  mediaType: string;
  updatedAt: string | null;
}

/** One list page. `nextCursor` is null when the host has no further page. */
export interface KnowledgeListPage {
  nodes: KnowledgeNode[];
  textRoot: string;
  governed: boolean;
  nextCursor: string | null;
}

/** An explicit single native query. The draft controls may have changed since it ran. */
export interface Search {
  keywords: string[];
  methods: string[];
  tags: string[];
  include_sources: boolean;
  include_inactive: boolean;
}

/** Display a line only for an original text coordinate. */
export interface Passage {
  snippet: string;
  line?: number;
  endLine?: number;
  location: string;
  keyword?: string;
}

/** Preserve native order and extent even for zero hits. */
export interface KnowledgeSearchPage {
  nodes: Array<{
    node: KnowledgeNode;
    passages: Passage[];
    version?: string;
    availability?: string;
    locations?: number;
  }>;
  applied: Search;
  generation?: string;
  coverage: string;
  partial: boolean;
  limit: number;
}

/** History sends no author identity. */
export interface PageHistory {
  status: "ok" | "absent" | "denied" | "invalid" | "failed";
  entries: { commit: string; time: number; paths: string[] }[];
}

/** Settlement of one native human action. */
export interface Saved {
  version: string;
  changed: boolean;
  digest: string;
  marks: { field: string; submitted: string; saved: string }[];
}

/** Governed facts projected from the exact accepted page bytes. */
export interface KnowledgePageFacts {
  type: string;
  title: string;
  openkitStatus: string;
  status: string;
  reviewState: string;
  sensitivity: string;
  freshness: string;
  validity: string;
  staleAfter?: string;
  staleAfterExpired?: boolean;
  validUntilEvent?: string;
  eventFired?: boolean;
  reviewBy?: string;
  staleReview?: boolean;
  supersedes: string[];
  supersededBy: string[];
  eligible: boolean;
}

/** A read with the identity supplied by that exact native response. */
export interface KnowledgeRead {
  node: KnowledgeNode;
  body: string | null;
  version: string;
  truncated: boolean;
  historical?: boolean;
  identity?: { readId: string; library: string; page: string; editable: boolean };
  /** Exact host read label, when the host exposes governance. */
  label?: string;
  /** Facts from the same accepted bytes; absent for raw and ungoverned reads. */
  facts?: KnowledgePageFacts;
}

/** Thrown by `saveText` when `expectedVersion` is no longer current. */
export interface KnowledgeVersionConflict {
  kind: "version-conflict";
  currentVersion: string;
}

/** The desktop adapter is the only host surface used by the knowledge browser. */
export interface KnowledgeClient {
  list(parentId: string | null, cursor?: string): Promise<KnowledgeListPage>;
  read(id: string, revision?: string): Promise<KnowledgeRead>;
  search(query: Search): Promise<KnowledgeSearchPage>;
  history(path: string): Promise<PageHistory>;
  refresh(): Promise<{ complete: boolean; files: number }>;
  /** Stage an unapproved candidate. Only native Save can start the operation. */
  saveText(
    read: KnowledgeRead | null,
    body: string | null,
    dirty: boolean,
    started: (settled: Promise<Saved>) => void,
  ): void;
  importFile(): Promise<{ node: KnowledgeNode; bytes: number }>;
  chooseLibrary(): void;
  appearance(mode: string): void;
  composition(active: boolean): void;
  external(url: string): void;
}

/** True when `saveText` rejected because the page version moved. */
export function isKnowledgeVersionConflict(error: unknown): error is KnowledgeVersionConflict {
  if (typeof error !== "object" || error === null) return false;
  const record = error as { kind?: unknown; currentVersion?: unknown };
  return record.kind === "version-conflict" && typeof record.currentVersion === "string";
}
