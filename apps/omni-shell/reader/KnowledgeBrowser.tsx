import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import {
  isKnowledgeVersionConflict,
  type KnowledgeClient,
  type KnowledgeNode,
  type KnowledgeRead,
  type KnowledgeSearchPage,
  type PageHistory,
  type Passage,
  type Saved,
} from "./client";
import { allowEdit, allowImport } from "./capabilities";
import {
  delimiterChange,
  openAccepted,
  reconstructDraft,
  rememberDraft,
  type DraftMark,
} from "./lineEndings";
import { Markdown } from "./Markdown";
import "./knowledge.css";

/** One window and a synchronously advanced native library generation. */
export interface KnowledgeBrowserProps {
  client: KnowledgeClient;
  rootId: string | null;
  rootGeneration: { current: number };
  offline: boolean;
  setOffline: (offline: boolean) => void;
  reconnect: number;
  compareRequest: number;
}

/** Never carry an accepted identity between two independent reads. */
interface DraftSession {
  base: KnowledgeRead;
  mark: DraftMark;
  history: DraftMark[];
  range: [number, number];
  blocked: boolean;
  conflict?: string;
  unknown?: boolean;
}

/** An authorized attachment, including its original accepted revision. */
function draftKey(root: string | null, page: KnowledgeRead) {
  return JSON.stringify([root, page.identity?.library, page.identity?.page, page.node.id]);
}

/** Prepare the exact textarea mapping before its first edit. */
function begin(page: KnowledgeRead): DraftSession {
  const mark = openAccepted(page.body ?? "");
  return { base: page, mark, range: [0, 0], history: rememberDraft([], mark), blocked: false };
}

/** Resolve both supported separators without changing the submitted spelling. */
function values(input: string) {
  const distinct = new Map<string, string>();
  for (const text of input
    .split(/[,，]/)
    .map((x) => x.trim())
    .filter(Boolean))
    if (!distinct.has(text.toLowerCase())) distinct.set(text.toLowerCase(), text);
  return Array.from(distinct.values());
}

const methods = { bm25: "Full text", regex: "Grep", literal: "Literal", files: "Files", tags: "Tags" };
const historyLabels = {
  ok: "Accepted history",
  absent: "No accepted history is available for this path.",
  denied: "Reading history is denied.",
  failed: "Reading history failed.",
  invalid: "History is not available for this path.",
};

/** Project exact read facts into display rows without lifecycle fallback or invention. */
function pageFactRows(read: KnowledgeRead): Array<[string, string]> {
  const facts = read.facts;
  if (!facts) {
    return read.label === "ungoverned_source" ? [["label", "ungoverned_source"]] : [];
  }
  const rows: Array<[string, string]> = [
    ["type", facts.type],
    ["title", facts.title],
    ["openkit_status", facts.openkitStatus],
    ["status", facts.status],
    ["review_state", facts.reviewState],
    ["sensitivity", facts.sensitivity],
    ["freshness", facts.freshness],
    ["validity", facts.validity],
    ["eligible", String(facts.eligible)],
  ];
  if (facts.staleAfter !== undefined) rows.push(["stale_after", facts.staleAfter]);
  if (facts.staleAfterExpired !== undefined) {
    rows.push(["stale_after_expired", String(facts.staleAfterExpired)]);
  }
  if (facts.validUntilEvent !== undefined) {
    rows.push(["valid_until_event", facts.validUntilEvent]);
  }
  if (facts.eventFired !== undefined) rows.push(["event_fired", String(facts.eventFired)]);
  if (facts.reviewBy !== undefined) rows.push(["review_by", facts.reviewBy]);
  if (facts.staleReview !== undefined) rows.push(["stale_review", String(facts.staleReview)]);
  if (facts.supersedes.length > 0) rows.push(["supersedes", facts.supersedes.join(", ")]);
  return rows;
}

/** Keep the accepted header out of prose. Preserve it in the original document and line numbers. */
function prose(source: string) {
  return source.replace(/^---\n[\s\S]*?\n---(?:\n|$)/, "");
}

/** A visual and textual match indicator. Never evaluate a user regex in the browser. */
function excerpt({ snippet, keyword }: Passage) {
  const at = keyword ? snippet.toLowerCase().indexOf(keyword.toLowerCase()) : -1;
  if (!keyword || at < 0) return snippet;
  return (
    <>
      {snippet.slice(0, at)}
      <mark>{snippet.slice(at, at + keyword.length)}</mark>
      {snippet.slice(at + keyword.length)}
    </>
  );
}

/** Adapt the pinned browser's request scope to independent panes and native root switches.
 * Test the same generation after every await, including failure, cleanup and deferred focus. */
function requestScope(root: { current: number }, setOffline: (offline: boolean) => void) {
  const library = root.current;
  const generations = new Map<string, number>();
  return (pane: string, advance = true) => {
    const started = (generations.get(pane) ?? 0) + Number(advance);
    generations.set(pane, started);
    return (error?: unknown) => {
      const current = root.current === library && generations.get(pane) === started;
      if (current && error instanceof Error && error.message === "timeout") setOffline(true);
      return current;
    };
  };
}

/** Hold only in-memory drafts across root changes. All visible content resets together. */
export function KnowledgeBrowser(props: KnowledgeBrowserProps) {
  const drafts = useRef(new Map<string, DraftSession>());
  return <Workspace key={props.rootGeneration.current} {...props} drafts={drafts.current} />;
}

/** The visible browser and editor of one selected library. */
function Workspace({
  client,
  rootId,
  rootGeneration,
  offline,
  setOffline,
  reconnect,
  compareRequest,
  drafts,
}: KnowledgeBrowserProps & { drafts: Map<string, DraftSession> }) {
  const [scope] = useState(() => requestScope(rootGeneration, setOffline));
  const pendingSave = useRef<DraftSession | null>(null);
  const requested = useRef<(() => void) | null>(null);
  const [opening, setOpening] = useState(false);
  const [recheck, setRecheck] = useState(false);
  const [importStatus, setImportStatus] = useState("");
  const [folders, setFolders] = useState<Record<string, KnowledgeNode[]>>({});
  const [expanded, setExpanded] = useState<string[]>([]);
  const [textRoot, setTextRoot] = useState("");
  const [governed, setGoverned] = useState(false);
  const [drawer, setDrawer] = useState(false);
  const [settings, setSettings] = useState(false);
  const [mode, setMode] = useState(document.documentElement.dataset.scheme ?? "system");
  const [query, setQuery] = useState("");
  const [tags, setTags] = useState("");
  const [enabled, setEnabled] = useState(["bm25"]);
  const [sources, setSources] = useState(false);
  const [inactive, setInactive] = useState(false);
  const [result, setResult] = useState<KnowledgeSearchPage | null>(null);
  const [loading, setLoading] = useState("");
  const [listError, setListError] = useState("");
  const [selected, setSelected] = useState<KnowledgeRead | null>(null);
  const [history, setHistory] = useState<PageHistory | null>(null);
  const [docked, setDocked] = useState(false);
  const [facts, setFacts] = useState(false);
  const factsButton = useRef<HTMLButtonElement>(null);
  const factsClose = useRef<HTMLButtonElement>(null);
  const [notice, setNotice] = useState("");
  const [line, setLine] = useState<number>();
  const [index, setIndex] = useState("Index status unknown.");
  const [refreshing, setRefreshing] = useState(false);
  const [importing, setImporting] = useState(false);
  const [editing, setEditing] = useState<DraftSession | null>(null);
  const [comparing, setComparing] = useState(false);
  const [winner, setWinner] = useState<KnowledgeRead | null>(null);
  const [saving, setSaving] = useState(false);
  const [receipt, setReceipt] = useState<Saved | null>(null);
  const [composing, setComposing] = useState(false);
  const composingNow = useRef(false);
  const compositionStart = useRef<DraftSession | null>(null);
  const candidate = useRef(0);
  const before = useRef<[number, number] | undefined>(undefined);
  const editor = useRef<HTMLTextAreaElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const sidebar = useRef<HTMLElement>(null);
  const menu = useRef<HTMLButtonElement>(null);
  const resultOpener = useRef<HTMLButtonElement | null>(null);
  const preview = useRef<HTMLElement>(null);
  const reconstructed =
    editing && !editing.blocked ? reconstructDraft(editing.mark.draft, editing.mark.styles) : null;
  const dirty = editing !== null && reconstructed !== editing.base.body;
  const library = rootId?.split("/").pop() ?? "Library";

  /** A later gesture cancels page navigation, never an approved native publication. */
  function stayHere() {
    requested.current = null;
    scope("navigation");
    scope("preview");
    setOpening(false);
  }

  /** A selection range matters when two adjacent lines have identical visible text. */
  useLayoutEffect(() => {
    const field = editor.current;
    if (!field || !editing || settings) return;
    if (
      document.activeElement !== field &&
      document.activeElement !== search.current &&
      !composingNow.current
    ) {
      field.focus();
      field.setSelectionRange(...editing.range);
    }
    const capture = () => {
      before.current = [field.selectionStart, field.selectionEnd];
    };
    field.addEventListener("beforeinput", capture);
    return () => field.removeEventListener("beforeinput", capture);
  }, [editing?.base.node.id, settings]);

  /** Map one committed value, leaving unmappable drafts available to copy. */
  function change(field: HTMLTextAreaElement, inputType: string) {
    stayHere();
    const previous = compositionStart.current ?? editing;
    if (!previous) return;
    const draft = field.value;
    const range: [number, number] = [field.selectionStart, field.selectionEnd];
    const selection = compositionStart.current?.range ?? before.current;
    before.current = undefined;
    if (draft === previous.mark.draft) {
      setEditing(
        (current) =>
          current && {
            ...current,
            mark: previous.mark,
            history: previous.history,
            blocked: previous.blocked,
            range,
          },
      );
      return;
    }
    const next = delimiterChange(previous.history, previous.mark, draft, range[1], inputType, selection);
    setEditing(
      (current) =>
        current && {
          ...current,
          mark: { draft, styles: next.styles ?? [] },
          range,
          history: next.history,
          blocked: previous.blocked || !next.styles,
        },
    );
  }

  /** Suppress shell shortcuts while the IME owns the candidate, including its final key. */
  function composition(active: boolean) {
    const generation = ++candidate.current;
    if (active) {
      stayHere();
      composingNow.current = true;
      setComposing(true);
      client.composition(true);
      compositionStart.current =
        editing && document.activeElement === editor.current
          ? { ...editing, range: [...editing.range] }
          : null;
    } else {
      const original = compositionStart.current;
      compositionStart.current = null;
      requestAnimationFrame(() => {
        if (generation !== candidate.current) return;
        const field = editor.current;
        if (field && original && field.value === original.mark.draft && document.activeElement === field) {
          field.setSelectionRange(...original.range);
          setEditing(
            (current) =>
              current && {
                ...current,
                mark: original.mark,
                history: original.history,
                range: original.range,
                blocked: original.blocked,
              },
          );
        }
        composingNow.current = false;
        client.composition(false);
        setComposing(false);
      });
    }
  }

  /** Refresh only on request, retaining the previous published generation on incomplete work. */
  async function refresh() {
    if (refreshing || offline) return;
    const current = scope("refresh");
    setRefreshing(true);
    try {
      const status = await client.refresh();
      if (!current()) return;
      setIndex(
        status.complete
          ? `Index refreshed. ${status.files} files. Embeddings off.`
          : "Refresh incomplete. Previous index retained if available. Embeddings off.",
      );
    } catch (error) {
      if (current(error)) setIndex("Refresh failed. Check the index before trying again.");
    } finally {
      if (current()) setRefreshing(false);
    }
  }

  /** Navigate through the same reader and never put an authored URL into the WebView. */
  function follow(href: string) {
    if (!selected || offline) return;
    try {
      if (/^https?:\/\//i.test(href)) {
        const url = new URL(href);
        if (url.username || url.password) throw new Error();
        if (window.confirm("Open in your browser?\n" + url.href)) client.external(url.href);
        return;
      }
      if (/^(\/\/|[a-z][a-z0-9+.-]*:)/i.test(href)) throw new Error();
      const [path, anchor] = href.split("#").map(decodeURIComponent);
      if (!path && anchor) {
        const heading = document.getElementById("section-" + anchor.toLowerCase());
        if (!heading) throw new Error();
        heading.focus();
        return;
      }
      const parts = path.startsWith("/") ? [] : selected.node.id.split("/").slice(0, -1);
      for (const part of path.split("/")) {
        if (!part || part === ".") continue;
        if (part === "..") {
          if (!parts.pop()) throw new Error();
        } else parts.push(part);
      }
      void openPage(parts.join("/"), undefined, undefined, undefined, anchor);
    } catch {
      setNotice("This link cannot be opened.");
    }
  }

  /** Arrow navigation stays in the current result or tree, independent of page selection. */
  function move(event: KeyboardEvent<HTMLDivElement>) {
    if (composingNow.current) return;
    const rows = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>(".knowledge-ui-title"));
    const index = rows.indexOf(event.target as HTMLButtonElement);
    if (index < 0) return;
    const row = rows[index];
    const path = row.dataset.path ?? "";
    const open = row.getAttribute("aria-expanded");
    let next = index;
    switch (event.key) {
      case "ArrowDown":
        next++;
        break;
      case "ArrowUp":
        next--;
        break;
      case "Home":
        next = 0;
        break;
      case "End":
        next = rows.length - 1;
        break;
      case "ArrowRight":
        if (open === "false") row.click();
        else if (open && rows[index + 1]?.dataset.path?.startsWith(path + "/")) next++;
        break;
      case "ArrowLeft":
        if (open === "true") row.click();
        else next = rows.findIndex((item) => item.dataset.path === path.split("/").slice(0, -1).join("/"));
        break;
      default:
        return;
    }
    event.preventDefault();
    rows[next]?.focus();
  }

  /** One ordered tree of directly browsed children. */
  function tree(parent: string, depth = 0): ReactNode {
    return folders[parent]?.map((node) => {
      const folder = node.kind === "folder";
      const open = expanded.includes(node.id);
      return (
        <li key={node.id} style={{ paddingInlineStart: depth ? 12 : 0 }}>
          <button
            type="button"
            className="knowledge-ui-title"
            title={node.id}
            data-path={node.id}
            aria-expanded={folder ? open : undefined}
            aria-current={selected?.node.id === node.id}
            onClick={() => (folder ? toggle(node.id) : void openPage(node.id))}
          >
            {folder && <span aria-hidden="true">{open ? "▾ " : "▸ "}</span>}
            {node.title}
          </button>
          {open && (
            <ul>
              {tree(node.id, depth + 1)}
              {folders[node.id]?.length === 0 && <li>Empty folder</li>}
            </ul>
          )}
        </li>
      );
    });
  }

  /** Search results keep applied conditions even when current controls differ. */
  function results(page: KnowledgeSearchPage) {
    const applied = page.applied;
    return (
      <>
        <p className="meta">
          {applied.keywords.join(", ")} · {applied.methods.join(", ")}
          {applied.tags.length > 0 && " · Require all tags " + applied.tags.join(", ")}
          {applied.include_sources && " · Include sources"}
          {applied.include_inactive && " · Include inactive"}
        </p>
        <p className="meta" role="status">
          Coverage {page.coverage} · Limit {page.limit} · {page.nodes.length} files
          {page.generation && " · Generation " + page.generation}
        </p>
        {!page.nodes.length && (
          <p>
            {page.partial
              ? "No matches in the searched portion."
              : "No matches. Clear search or change the filters."}
          </p>
        )}
        <ul id="omni-hits">
          {page.nodes.map(({ node, passages, version, availability, locations }) => (
            <li className="knowledge-ui-row" key={node.id}>
              <button
                className="knowledge-ui-title"
                data-path={node.id}
                title={node.id}
                aria-current={selected?.node.id === node.id}
                onClick={(event) => {
                  resultOpener.current = event.currentTarget;
                  void openPage(node.id, undefined, passages[0], version);
                }}
              >
                {node.title !== node.id && (
                  <strong>
                    {node.title}
                    <br />
                  </strong>
                )}
                {node.id}
              </button>
              <small>
                {node.kind === "page" ? "Page" : "Source"} {version?.slice(0, 10)}
                {availability && " · " + availability}
                {locations !== undefined &&
                  " · " + locations + (locations === 1 ? " location" : " locations")}
              </small>
              {passages.map((passage, i) => (
                <button
                  className="link knowledge-ui-snippet"
                  key={i}
                  onClick={(event) => {
                    resultOpener.current = event.currentTarget;
                    void openPage(node.id, undefined, passage, version);
                  }}
                >
                  {passage.location} · {excerpt(passage)}
                </button>
              ))}
            </li>
          ))}
        </ul>
      </>
    );
  }

  /** Plain, numbered evidence includes the complete authored header in the line count. */
  function content(read: KnowledgeRead) {
    if (!read.body && read.body !== "") return <p>Preview unavailable for this file.</p>;
    if (line) {
      const lines = read.body.split("\n");
      return (
        <>
          <button onClick={() => setLine(undefined)}>Formatted reading</button>
          <pre tabIndex={0} aria-label="Original text with numbered evidence">
            {lines.slice(0, line - 1).join("\n")}
            {"\n"}
            <mark id="evidence" tabIndex={-1}>
              {line} {lines[line - 1]}
            </mark>
            {"\n"}
            {lines.slice(line).join("\n")}
          </pre>
        </>
      );
    }
    if (read.body.includes("\0") || (read.body.includes("\uFFFD") && !read.identity))
      return <p>Preview unavailable for this file.</p>;
    return read.identity || read.node.mediaType === "text/markdown" ? (
      <Markdown source={read.identity ? prose(read.body) : read.body} follow={follow} />
    ) : (
      <pre>{read.body}</pre>
    );
  }

  /** State and facts must correspond to the same authorized revision. */
  function documentView(page: KnowledgeRead) {
    const state = page.facts;
    const title = state?.title || page.node.title;
    return (
      <article aria-label="Preview" hidden={settings}>
        <p className="meta">{page.node.id}</p>
        <h1 tabIndex={-1}>{title}</h1>
        <p className="trust">
          {state ? (
            <>
              <span className="kind">{page.historical ? "Historical" : "Page"}</span>{" "}
              {!state.eligible && <>Inactive · {state.openkitStatus} · </>}
              {state.status} · <code>{page.version}</code>
              {state.staleAfterExpired && <span className="notice"> · Stale date passed</span>}
              {state.eventFired && <span className="notice"> · Validity event occurred</span>}
              {state.staleReview && <span className="notice"> · Review due</span>}
            </>
          ) : (
            "Source text. No publication review."
          )}
        </p>
        {page.truncated && <p role="alert">Partial preview. This file exceeds the read limit.</p>}
        <div className="actions">
          {allowEdit && !editing && !page.historical && page.identity?.editable && state?.eligible && (
            <button
              disabled={offline || opening || recheck}
              onClick={() => {
                stayHere();
                setEditing(begin(page));
              }}
            >
              Edit
            </button>
          )}
          {recheck && !opening && !saving && (
            <button disabled={offline} onClick={() => void openPage(page.node.id)}>
              Reopen to verify before editing
            </button>
          )}
          <button
            ref={factsButton}
            aria-expanded={facts}
            onClick={() => {
              setFacts(!facts);
              if (!facts && !docked) requestAnimationFrame(() => factsClose.current?.focus());
            }}
          >
            Facts
          </button>
          {page.historical && <button onClick={() => void openPage(page.node.id)}>Return to current</button>}
          {result && (
            <button
              onClick={() => {
                if (matchMedia("(max-width:799px)").matches) setDrawer(true);
                else focusResults();
              }}
            >
              Back to results
            </button>
          )}
        </div>
        {editing && editorView(editing)}
        <div className="knowledge-ui-document">
          <div className="knowledge-ui-body">{content(page)}</div>
          {facts && (
            <aside className="knowledge-ui-facts" aria-label="Page facts">
              <button ref={factsClose} onClick={closeFacts}>
                Close
              </button>
              <dl>
                {pageFactRows(page).map(([name, value]) => (
                  <div key={name}>
                    <dt>{name}</dt>
                    <dd>{value}</dd>
                  </div>
                ))}
                {page.identity && (
                  <div>
                    <dt>Page ID</dt>
                    <dd>{page.identity.page}</dd>
                  </div>
                )}
                {state && state.supersededBy.length > 0 && (
                  <div>
                    <dt>superseded_by</dt>
                    {state.supersededBy.map((id) => (
                      <dd key={id}>
                        <button className="link" onClick={() => void openPage(textRoot + "/" + id + ".md")}>
                          {id}
                        </button>
                      </dd>
                    ))}
                  </div>
                )}
                {receipt?.version === page.version && (
                  <div>
                    <dt>Content digest</dt>
                    <dd>{receipt.digest}</dd>
                  </div>
                )}
                {receipt?.version === page.version &&
                  receipt.marks.map((mark) => (
                    <div key={mark.field}>
                      <dt>{mark.field}</dt>
                      <dd>
                        {mark.submitted} → {mark.saved}
                      </dd>
                    </div>
                  ))}
              </dl>
            </aside>
          )}
        </div>
        <details id="omni-history">
          <summary>History</summary>
          <p id="omni-history-status">{history ? historyLabels[history.status] : "Loading history…"}</p>
          <ol id="omni-history-list">
            {history?.entries.map((entry) => (
              <li key={entry.commit}>
                <button className="link" onClick={() => void openPage(page.node.id, entry.commit)}>
                  {entry.commit}
                </button>{" "}
                <time dateTime={new Date(entry.time * 1000).toISOString()}>
                  {new Date(entry.time * 1000).toLocaleString()}
                </time>{" "}
                {entry.paths.join(", ")}
              </li>
            ))}
          </ol>
        </details>
      </article>
    );
  }

  /** Keep the textarea mounted during composition, comparison, conflict and settlement. */
  function editorView(session: DraftSession) {
    return (
      <>
        <label>
          Page body
          <textarea
            ref={editor}
            aria-label="Page body"
            spellCheck={false}
            value={session.mark.draft}
            onSelect={(event) => {
              const field = event.currentTarget;
              session.range = [field.selectionStart, field.selectionEnd];
            }}
            onChange={(event) =>
              change(event.currentTarget, (event.nativeEvent as InputEvent).inputType ?? "")
            }
          />
        </label>
        <div className="actions">
          <span role="status">{saving ? "Saving" : dirty ? "Unsaved" : "Unchanged"}</span>
          <button
            onClick={async () => {
              try {
                await navigator.clipboard.writeText(reconstructed ?? session.mark.draft);
                setNotice("Draft copied.");
              } catch {
                editor.current?.select();
                setNotice("Copy the selected draft using the keyboard.");
              }
            }}
          >
            Copy draft
          </button>
          {session.conflict && <button onClick={() => void compare()}>Compare</button>}
          <button
            disabled={saving}
            onClick={() => {
              if (dirty && !window.confirm("Discard this unsaved draft?")) return;
              stayHere();
              scope("comparison");
              drafts.delete(draftKey(rootId, session.base));
              setEditing(null);
              setComparing(false);
              setWinner(null);
            }}
          >
            {dirty ? "Discard draft" : "Cancel"}
          </button>
        </div>
        {session.blocked && (
          <p role="alert">Could not keep the line endings. Copy your draft before continuing.</p>
        )}
        {session.unknown && <p role="alert">Outcome unknown. Check History before another save.</p>}
        {session.conflict && (
          <p className="knowledge-ui-conflict" role="alert">
            This page changed. Current version {session.conflict}.
          </p>
        )}
        {comparing && (
          <>
            <div className="comparison">
              <div>
                <h3>{winner ? "Current page" : "Original page"}</h3>
                <pre>{(winner ?? session.base).body}</pre>
              </div>
              <div>
                <h3>Your draft</h3>
                <pre>{session.mark.draft}</pre>
              </div>
            </div>
            <div className="actions">
              <button
                onClick={() => {
                  scope("comparison");
                  setComparing(false);
                }}
              >
                Close comparison
              </button>
              {winner?.identity?.editable && (
                <button
                  onClick={() => {
                    if (
                      !window.confirm(
                        "Use this current revision as the base for your draft? Check the changes before saving.",
                      )
                    )
                      return;
                    setSelected(winner);
                    setRecheck(false);
                    setEditing({ ...session, base: winner, conflict: undefined });
                    setWinner(null);
                  }}
                >
                  Reconcile against current
                </button>
              )}
            </div>
          </>
        )}
      </>
    );
  }

  /** Modes are local to this window. Radio previews never change another card's scheme. */
  function preferences() {
    return (
      <article id="omni-settings">
        <h1 tabIndex={-1}>Settings</h1>
        <h2>Appearance</h2>
        <div className="appearance actions" role="radiogroup" aria-label="Appearance">
          {["System", "Light", "Dark"].map((label) => {
            const value = label.toLowerCase();
            return (
              <label data-scheme={value} key={value}>
                <input
                  type="radio"
                  name="appearance"
                  checked={mode === value}
                  onChange={() => {
                    document.documentElement.dataset.scheme = value;
                    client.appearance(value);
                    setMode(value);
                  }}
                />
                {label}
              </label>
            );
          })}
        </div>
        <h2>Index</h2>
        <p>
          {rootId} · {textRoot}/
        </p>
        <p>Lexical index. Embeddings off.</p>
        {result && (
          <p>
            Last search · {result.coverage}
            {result.generation && " · Generation " + result.generation}
          </p>
        )}
      </article>
    );
  }

  /** One form handles keyboard submission for keywords and required tags. */
  function searchRow() {
    return (
      <form
        className="search"
        inert={drawer}
        onFocusCapture={stayHere}
        onChangeCapture={stayHere}
        onSubmit={(event) => {
          event.preventDefault();
          if (!composingNow.current) void submitSearch();
        }}
      >
        <div className="toolbar">
          <button
            type="button"
            className="drawer-toggle"
            ref={menu}
            aria-expanded={drawer}
            onClick={() => setDrawer(!drawer)}
          >
            Browse
          </button>
          <div className="query">
            <input
              type="text"
              id="omni-query"
              ref={search}
              aria-label="Search"
              placeholder="Search this library"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
            {(query || tags || result) && (
              <button type="button" onClick={clearSearch}>
                Clear search
              </button>
            )}
          </div>
          <button className="primary" type="submit" disabled={offline}>
            Search pages
          </button>
        </div>
        <div className="toolbar methods">
          {Object.entries(methods).map(([id, label]) => (
            <button
              key={id}
              id={id === "regex" ? "omni-grep" : id === "tags" ? "omni-tags-method" : "omni-" + id}
              type="button"
              aria-pressed={enabled.includes(id)}
              onClick={() =>
                setEnabled((previous) =>
                  previous.includes(id) ? previous.filter((x) => x !== id) : [...previous, id],
                )
              }
            >
              {label}
              {id === "regex" && " (regular expression)"}
            </button>
          ))}
          <input
            id="omni-tags"
            aria-label="Require all tags"
            placeholder="Require all tags"
            value={tags}
            onChange={(event) => setTags(event.target.value)}
          />
          {governed && (
            <>
              <label>
                <input
                  type="checkbox"
                  checked={sources}
                  onChange={(event) => setSources(event.target.checked)}
                />
                Include sources
              </label>
              <label>
                <input
                  type="checkbox"
                  checked={inactive}
                  onChange={(event) => setInactive(event.target.checked)}
                />
                Include inactive
              </label>
            </>
          )}
        </div>
        {!enabled.length && <p role="alert">Select a search method.</p>}
      </form>
    );
  }

  /** Return to the exact trigger without trapping focus in the non-modal details. */
  function closeFacts() {
    setFacts(false);
    factsButton.current?.focus();
  }

  /** Use the reader's available content width, independently of the navigation breakpoint. */
  useLayoutEffect(() => {
    const panel = preview.current;
    if (!panel) return;
    const observer = new ResizeObserver(([entry]) => {
      const fits =
        entry.contentRect.width >= 47 * parseFloat(getComputedStyle(document.documentElement).fontSize);
      if (fits !== docked) {
        setDocked(fits);
        setFacts(fits);
      }
    });
    observer.observe(panel);
    const media = matchMedia("(max-width:799px)");
    const reset = () => setDrawer(false);
    media.addEventListener("change", reset);
    return () => {
      observer.disconnect();
      media.removeEventListener("change", reset);
    };
  }, [docked]);

  /** Close the narrow modal and return keyboard control after removing inert. */
  function closeDrawer() {
    setDrawer(false);
    requestAnimationFrame(() => menu.current?.focus());
  }

  /** Dismiss the top transient surface. Do not intercept native editing commands. */
  useEffect(() => {
    const handle = (e: globalThis.KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229 || composingNow.current) return;
      if (drawer && e.key === "Tab" && sidebar.current) {
        const controls = Array.from(
          sidebar.current.querySelectorAll<HTMLButtonElement>("button:enabled"),
        ).filter((button) => button.getClientRects().length);
        if (document.activeElement === (e.shiftKey ? controls[0] : controls.at(-1))) {
          e.preventDefault();
          (e.shiftKey ? controls.at(-1) : controls[0])?.focus();
        }
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        stayHere();
        setDrawer(false);
        setSettings(false);
        requestAnimationFrame(() => search.current?.focus());
      } else if (e.key === "Escape") {
        if (drawer) {
          closeDrawer();
        } else if (facts && !docked && !settings) {
          closeFacts();
        } else if (comparing) {
          scope("comparison");
          setComparing(false);
        } else if (settings) setSettings(false);
      }
    };
    document.addEventListener("keydown", handle);
    return () => document.removeEventListener("keydown", handle);
  }, [drawer, settings, comparing, scope, facts, docked]);

  /** The result list stays mounted, retaining its scroll position across a narrow drawer close. */
  function focusResults() {
    const row = resultOpener.current;
    const panel = sidebar.current;
    const target = row?.getClientRects().length
      ? row
      : (panel?.querySelector<HTMLButtonElement>(".navigation div:not([hidden]) [aria-current=true]") ??
        panel?.querySelector<HTMLButtonElement>(".knowledge-ui-title, .drawer-toggle"));
    target?.focus();
  }

  useLayoutEffect(() => {
    if (drawer) focusResults();
  }, [drawer]);

  /** Retain exact in-memory edits under the original root and logical page. */
  useLayoutEffect(() => {
    if (editing) {
      const key = draftKey(rootId, editing.base);
      if (dirty || editing.conflict || editing.unknown) drafts.set(key, editing);
      else drafts.delete(key);
    }
    const armed =
      editing &&
      !opening &&
      !recheck &&
      !drawer &&
      !settings &&
      !offline &&
      !saving &&
      !importing &&
      !composing &&
      !editing.conflict &&
      !editing.unknown &&
      !editing.blocked;
    client.saveText(
      armed ? editing.base : null,
      armed ? reconstructed : null,
      drafts.size > 0,
      (operation) => {
        if (editing) void settleSave(editing, operation);
      },
    );
  }, [editing, selected, settings, offline, saving, importing, composing, rootId, opening, recheck, drawer]);

  /** Compare only an authorized current read. A version change stays a conflict. */
  async function compare() {
    if (!editing || offline || saving || opening) return;
    const active = scope("comparison");
    setWinner(null);
    setComparing(true);
    if (!editing.conflict) return;
    try {
      const current = await client.read(editing.base.node.id);
      if (!active()) return;
      if (
        current.identity?.library !== editing.base.identity?.library ||
        current.identity?.page !== editing.base.identity?.page ||
        current.truncated
      )
        throw new Error("unavailable");
      setWinner(current);
    } catch (error) {
      if (active(error)) setNotice("Current text unavailable. Copy your draft.");
    }
  }

  useEffect(() => {
    if (compareRequest && editing) void compare();
  }, [compareRequest]);

  /** Report only the owner's receipt, including no-op corrections. */
  function summary(saved: Saved) {
    const outcome = saved.changed ? "Saved · Published" : "Unchanged · No publication";
    const marks = saved.marks.map((mark) => mark.field).join(", ");
    return outcome + " " + saved.version + (marks ? " · Automatic corrections to " + marks : "");
  }

  /** Replace only the part of the tree that native Browse actually returned. */
  async function browse(path: string) {
    const branch = scope("branch:" + path);
    const current = scope("list");
    setLoading("Loading folder…");
    setListError("");
    try {
      const page = await client.list(path || null);
      if (!branch()) return;
      if (offline && path === "" && current()) setOffline(false);
      setTextRoot(page.textRoot);
      setGoverned(page.governed);
      setFolders((previous) => ({ ...previous, [path]: page.nodes }));
    } catch (error) {
      if (!branch() || !current(error)) return;
      setListError(
        error instanceof Error && error.message === "budget_exhausted"
          ? "Folder exceeds the 1,000 item limit. Further pages unavailable."
          : "Could not load this folder.",
      );
    } finally {
      if (current()) setLoading("");
    }
  }

  useEffect(() => {
    void browse("");
  }, [client, reconnect]);

  /** Expanding in place retains the current leaf and its focus identity. */
  function toggle(path: string) {
    if (offline) return;
    stayHere();
    if (expanded.includes(path)) {
      scope("branch:" + path);
      scope("list");
      setListError("");
      setLoading("");
      setExpanded(expanded.filter((item) => item !== path));
    } else {
      setExpanded([...expanded, path]);
      void browse(path);
    }
  }

  /** Reset all search scope choices and reveal the existing tree. */
  function clearSearch() {
    stayHere();
    scope("list");
    resultOpener.current = null;
    setQuery("");
    setTags("");
    setEnabled(["bm25"]);
    setSources(false);
    setInactive(false);
    setResult(null);
    setListError("");
    setLoading("");
    search.current?.focus();
  }

  /** The old result remains labelled by the last successful selection on query failure. */
  async function submitSearch() {
    const keywords = values(query);
    if (!keywords.length) {
      clearSearch();
      return;
    }
    if (!enabled.length || offline) return;
    stayHere();
    const current = scope("list");
    const focus = scope("navigation", false);
    setSettings(false);
    setListError("");
    setLoading("Searching…");
    try {
      const page = await client.search({
        keywords,
        methods: enabled,
        tags: values(tags),
        include_sources: governed && sources,
        include_inactive: governed && inactive,
      });
      if (!current()) return;
      resultOpener.current = null;
      setResult(page);
      if (focus() && matchMedia("(max-width:799px)").matches) setDrawer(true);
    } catch (error) {
      if (current(error)) setListError("Could not search. Check the selected methods and filters.");
    } finally {
      if (current()) setLoading("");
    }
  }

  /** Retire redacted history with the selected page, including a late error. */
  async function loadHistory(path: string) {
    const current = scope("history");
    setHistory(null);
    try {
      const page = await client.history(path);
      if (current()) setHistory(page);
    } catch (error) {
      if (current(error)) setHistory({ status: "failed", entries: [] });
    }
  }

  /** A fresh read is required before restoring a previous base or showing a history revision. */
  async function openPage(
    path: string,
    revision?: string,
    passage?: Passage,
    version?: string,
    anchor?: string,
  ) {
    if (offline || composingNow.current) return;
    if (pendingSave.current) {
      if (editing === pendingSave.current) {
        requested.current = () => void openPage(path, revision, passage, version, anchor);
      }
      return;
    }
    scope("navigation");
    const current = scope("preview");
    if (!selected) {
      scope("history");
      setHistory(null);
    }
    scope("comparison");
    setOpening(true);
    setRecheck(!!selected?.identity?.editable);
    setSettings(false);
    setDrawer(false);
    if (!docked) setFacts(false);
    setComparing(false);
    setWinner(null);
    setNotice("");
    try {
      const page = await client.read(path, revision);
      if (!current()) return;
      setRecheck(false);
      setEditing(null);
      setReceipt(null);
      setLine(undefined);
      setSelected(page);
      void loadHistory(path);
      const draft = drafts.get(draftKey(rootId, page));
      if (draft && page.identity?.editable && !page.historical) {
        setEditing({
          ...draft,
          base: { ...draft.base, identity: page.identity },
          conflict: page.version !== draft.base.version ? page.version : draft.conflict,
        });
      }
      if (passage?.line) {
        const lines = page.body?.split("\n");
        const text = lines?.slice(passage.line - 1, passage.endLine).join("\n");
        if (
          !lines ||
          !passage.endLine ||
          passage.endLine > lines.length ||
          (version && page.version !== version) ||
          (!version && (!passage.snippet || !text?.includes(passage.snippet.trim())))
        ) {
          setNotice("Stale evidence. Search again for the current passage.");
        } else setLine(passage.line);
      }
      requestAnimationFrame(() => {
        if (!current() || draft) return;
        const target = document.getElementById(anchor ? "section-" + anchor.toLowerCase() : "evidence");
        if (target) {
          target.focus();
          target.scrollIntoView({ block: "center" });
        } else {
          preview.current?.querySelector("h1")?.focus();
          preview.current?.scrollTo(0, 0);
        }
      });
    } catch (error) {
      if (!current(error)) return;
      if (!selected || selected.node.id === path) {
        // A failed read alone cannot distinguish denied History from a damaged repository.
        void loadHistory(path);
        setSelected(null);
        setEditing(null);
        setReceipt(null);
      }
      setNotice("Could not open that page.");
    } finally {
      if (current()) setOpening(false);
    }
  }

  /** A native file choice returns the actual parent even when the search row is active. */
  async function importChosen() {
    if (importing || offline || saving) return;
    const current = scope("import");
    const navigation = scope("navigation", false);
    const list = scope("list", false);
    setImportStatus("");
    setImporting(true);
    try {
      const { node, bytes } = await client.importFile();
      if (!current()) return;
      const parent = node.parentId;
      if (!parent) throw new Error("indeterminate");
      setImportStatus("Imported " + node.id + " · " + bytes + " bytes. Indexing pending.");
      if (!navigation() || !list() || loading || listError || opening) return;
      clearSearch();
      setExpanded((current) => (current.includes(parent) ? current : [...current, parent]));
      await browse(parent);
    } catch (error) {
      const code = error instanceof Error ? error.message : "";
      if (current() && code !== "cancelled")
        setImportStatus(
          code === "exists"
            ? "A file with that name already exists. Choose another name."
            : code === "indeterminate"
              ? "Outcome unknown. Check raw/ before importing again."
              : code === "budget_exhausted"
                ? "File too large for import. Choose a smaller file."
                : code === "source_unavailable"
                  ? "File changed or unavailable. Choose the original again."
                  : "Could not import that file.",
        );
    } finally {
      if (current()) setImporting(false);
    }
  }

  /** Settle the specific receipt separately from the subsequent authorized preview. */
  async function settleSave(submitted: DraftSession, operation: Promise<Saved>) {
    stayHere();
    scope("comparison");
    const active = scope("write");
    pendingSave.current = submitted;
    setSaving(true);
    setNotice("");
    let confirmed = false;
    try {
      const saved = await operation;
      if (!active()) return;
      setReceipt(saved);
      setNotice(summary(saved));
      void loadHistory(submitted.base.node.id);
      try {
        const page = await client.read(submitted.base.node.id);
        if (!active()) return;
        if (
          page.version !== saved.version ||
          page.truncated ||
          draftKey(rootId, page) !== draftKey(rootId, submitted.base)
        )
          throw new Error("revision changed");
        const unchanged = page.body === reconstructDraft(submitted.mark.draft, submitted.mark.styles);
        confirmed = true;
        setSelected(page);
        setEditing((current) => {
          if (current === submitted && !composingNow.current) return null;
          if (current && unchanged && page.identity?.editable) return { ...current, base: page };
          return current && { ...current, conflict: page.version };
        });
        if (drafts.get(draftKey(rootId, submitted.base)) === submitted)
          drafts.delete(draftKey(rootId, submitted.base));
        setComparing(false);
      } catch (error) {
        if (!active(error)) return;
        setNotice(summary(saved) + " · Preview unavailable.");
        setEditing((current) => current && { ...current, conflict: saved.version });
      }
    } catch (error) {
      if (!active()) return;
      if (isKnowledgeVersionConflict(error)) {
        setEditing((current) => current && { ...current, conflict: error.currentVersion });
      } else if (error instanceof Error && error.message === "indeterminate") {
        setEditing((current) => current && { ...current, unknown: true });
      } else {
        const failures: Record<string, string> = {
          attribution_unsafe: "Save blocked. Attribution would change unrelated text.",
          owner_required: "Only the library owner can save this page.",
          not_a_page: "This path cannot be edited.",
          signing_required: "Set up the History signer before saving.",
          invalid: "The draft is invalid. Check the page header and content.",
          unavailable: "The accepted page is unavailable.",
          budget_exhausted: "The draft exceeds the save limit.",
          busy: "The library is busy. Your draft is still here.",
        };
        setNotice(failures[error instanceof Error ? error.message : ""] ?? "Could not save this page.");
      }
    } finally {
      if (active()) {
        pendingSave.current = null;
        setSaving(false);
        const next = requested.current;
        requested.current = null;
        if (confirmed) next?.();
      }
    }
  }

  return (
    <div
      className="knowledge-ui"
      onKeyDownCapture={(event) => {
        if (
          composingNow.current &&
          !event.nativeEvent.isComposing &&
          event.keyCode !== 229 &&
          ["Enter", "Escape"].includes(event.key) &&
          compositionStart.current === null
        ) {
          event.stopPropagation();
          event.preventDefault();
        }
      }}
      onCompositionStartCapture={() => composition(true)}
      onCompositionEndCapture={() => composition(false)}
    >
      {drawer && <div className="backdrop" aria-hidden="true" onClick={closeDrawer} />}
      <aside
        ref={sidebar}
        role={drawer ? "dialog" : undefined}
        aria-modal={drawer || undefined}
        aria-label="Library"
        className={"knowledge-ui-list" + (drawer ? " open" : "")}
      >
        <button className="drawer-toggle" onClick={closeDrawer}>
          Close sidebar
        </button>
        <button
          className="brand"
          title={rootId ?? ""}
          onClick={() => {
            setSettings(false);
            clearSearch();
          }}
        >
          {library}
        </button>
        <small>
          {rootId} · {textRoot}/
        </small>
        <button id="omni-switch-library" disabled={importing || saving} onClick={client.chooseLibrary}>
          Switch library
        </button>
        <div className="navigation" onKeyDown={move}>
          <div hidden={settings}>
            <h2>{result ? "Results" : "Browse"}</h2>
            {loading && (
              <p className="loading" role="status">
                {loading}
              </p>
            )}
            {listError && <p role="alert">{listError}</p>}
            {result ? results(result) : <ul aria-label="Pages">{tree("")}</ul>}
            {folders[""]?.length === 0 && !result && !loading && (
              <p>Empty library. Choose another library to browse.</p>
            )}
          </div>
        </div>
        {allowImport && !settings && (
          <button disabled={offline || importing || saving} onClick={() => void importChosen()}>
            Import file
          </button>
        )}
        <button
          onClick={() => {
            stayHere();
            setSettings(!settings);
            setDrawer(false);
          }}
        >
          {settings ? "Back to app" : "Settings"}
        </button>
      </aside>
      {searchRow()}
      <main ref={preview} className="knowledge-ui-preview" tabIndex={-1} inert={drawer}>
        {opening && (
          <p className="loading" role="status">
            Opening page…
          </p>
        )}
        {(importing || importStatus) && (
          <p role="status">{importing ? "Import in progress…" : importStatus}</p>
        )}
        {notice && (
          <p className="knowledge-ui-status" role="status">
            {notice}
          </p>
        )}
        {settings && preferences()}
        {selected
          ? documentView(selected)
          : !settings && (
              <article>
                <h1>{library}</h1>
                {history && history.status !== "ok" && (
                  <p role="status" id="omni-history-status">
                    {historyLabels[history.status]}
                  </p>
                )}
                <p>Select a page or search the library.</p>
              </article>
            )}
      </main>
      <footer inert={drawer}>
        <span>{library}</span>
        <span id="omni-refresh-status" role="status">
          {refreshing ? "Refreshing index…" : index}
        </span>
        <button id="omni-refresh" disabled={refreshing || offline} onClick={() => void refresh()}>
          Refresh index
        </button>
      </footer>
    </div>
  );
}
