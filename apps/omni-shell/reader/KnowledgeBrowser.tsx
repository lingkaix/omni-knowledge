import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import type { KnowledgeRead, KnowledgeSearchPage } from "./client";
import { editor } from "./capabilities";
import type { Draft, WindowStore } from "./window";
import { Markdown } from "./Markdown";
import "./knowledge.css";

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

/** Only the view is mounted here. The window retains the entire editor state between visits. */
function PageInput({ store, draft }: { store: WindowStore; draft: Draft }) {
  const parent = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!parent.current || !editor) return;
    return editor.mount(parent.current, draft.state, (next) => store.update(draft, next));
  }, [store, draft]);
  return <div className="page-input" ref={parent} />;
}

/** Render the admitted window. Keep only mounted controls, sizing, scroll and focus here. */
export function KnowledgeBrowser({ store }: { store: WindowStore }) {
  const { root: rootId, folders, settings, mode, offline, notice, preview: current, result } = store;
  const root = folders.get("")?.value;
  const library = rootId?.split("/").pop() || "Library";
  const textRoot = root?.textRoot;
  const governed = root?.governed;
  const selected = current?.value;
  const editing = store.draft;
  const opening = current && !selected && !current.error;
  const history = current?.history;
  const receipt = current?.receipt;
  const preview = useRef<HTMLElement>(null);
  const sidebar = useRef<HTMLElement>(null);
  const menu = useRef<HTMLButtonElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const resultOpener = useRef<HTMLButtonElement>(null);
  const factsButton = useRef<HTMLButtonElement>(null);
  const factsClose = useRef<HTMLButtonElement>(null);
  const [drawer, setDrawer] = useState(false);
  const [facts, setFacts] = useState(false);
  const [docked, setDocked] = useState(false);
  const [line, setLine] = useState<number>();
  const [query, setQuery] = useState("");
  const [tags, setTags] = useState("");
  const [enabled, setEnabled] = useState(["bm25"]);
  const [sources, setSources] = useState(false);
  const [inactive, setInactive] = useState(false);

  /** Clear only the mounted search controls. */
  function clearSearch() {
    setQuery("");
    setTags("");
  }

  /** Move focus out of the drawer when opening a page. */
  function openPage(path: string) {
    setDrawer(false);
    setLine(undefined);
    store.open(path);
  }

  /** Navigate through the same reader and never put an authored URL into the WebView. */
  function follow(href: string) {
    if (!selected || offline) return;
    try {
      if (/^https?:\/\//i.test(href)) {
        const url = new URL(href);
        if (url.username || url.password) throw new Error();
        if (window.confirm("Open in your browser?\n" + url.href)) store.post({ op: "external", url: url.href });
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
      openPage(parts.join("/"));
    } catch {
      store.message("This link cannot be opened.");
    }
  }

  /** Arrow navigation stays in the current result or tree, independent of page selection. */
  function move(event: KeyboardEvent<HTMLDivElement>) {
    if (store.composing) return;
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
    const lane = folders.get(parent);
    if (lane?.error) return <li role="alert">{lane.error}</li>;
    if (!lane?.value) return <li role="status">Loading…</li>;
    return lane.value.nodes.map((node) => {
      const folder = node.kind === "folder";
      const open = folders.has(node.id);
      return (
        <li key={node.id} style={{ paddingInlineStart: depth ? 12 : 0 }}>
          <button
            type="button"
            className="knowledge-ui-title"
            title={node.id}
            data-path={node.id}
            aria-expanded={folder ? open : undefined}
            aria-current={selected?.node.id === node.id}
            onClick={() => (folder ? store.browse(node.id) : openPage(node.id))}
          >
            {folder && <span aria-hidden="true">{open ? "▾ " : "▸ "}</span>}
            {node.title}
          </button>
          {open && (
            <ul>
              {tree(node.id, depth + 1)}
              {folders.get(node.id)?.value?.nodes.length === 0 && <li>Empty folder</li>}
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
                  openPage(node.id);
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
                    openPage(node.id);
                  }}
                >
                  {passage.location} · {passage.snippet}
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
          {store.canEdit && !editing && (
            <button disabled={offline} onClick={() => store.edit()}>
              Edit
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
        <details id="omni-history" hidden={!history}>
          <summary>History</summary>
          <p id="omni-history-status">{history ? historyLabels[history.status] : "Loading history…"}</p>
          <ol id="omni-history-list">
            {history?.entries.map((entry) => (
              <li key={entry.commit}>
                <button className="link" disabled>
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

  /** Preserve a single editor across status redraws and confirmation dialogs. */
  function editorView(session: Draft) {
    const dirty = !session.state.doc.eq(session.original);
    return (
      <>
        <PageInput store={store} draft={session} />
        <div className="actions">
          <span role="status">{dirty ? "Unsaved" : "Unchanged"}</span>
          <button className="primary" disabled>
            Save
          </button>
          <button
            onClick={async () => {
              try {
                await navigator.clipboard.writeText(session.state.doc.sliceString(0, undefined, session.newline));
              } catch {
                store.message("Cannot copy the draft. Select and copy the text instead.");
              }
            }}
          >
            Copy draft
          </button>
          <button
            onClick={() => {
              if (!dirty || window.confirm("Discard the unsaved draft?")) store.discard();
            }}
          >
            {dirty ? "Discard draft" : "Cancel"}
          </button>
        </div>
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
                  onChange={() => store.appearance(value)}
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
        onSubmit={(event) => event.preventDefault()}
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
          <button className="primary" type="submit" disabled>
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
      if (e.isComposing || e.keyCode === 229 || store.composing) return;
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
        setDrawer(false);
        store.showSettings(false);
        requestAnimationFrame(() => search.current?.focus());
      } else if (e.key === "Escape") {
        if (drawer) {
          closeDrawer();
        } else if (facts && !docked && !settings) {
          closeFacts();
        } else if (settings) store.showSettings(false);
      }
    };
    document.addEventListener("keydown", handle);
    return () => document.removeEventListener("keydown", handle);
  }, [drawer, settings, store, facts, docked]);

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

  return (
    <div
      className="knowledge-ui"
      onCompositionStartCapture={() => store.composition(true)}
      onCompositionEndCapture={() => store.composition(false)}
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
            store.showSettings(false);
            clearSearch();
          }}
        >
          {library}
        </button>
        <small>
          {rootId && `${rootId} · ${textRoot}/`}
        </small>
        <button
          id="omni-switch-library"
          disabled={offline}
          onClick={() => store.post({ op: "chooseLibrary" })}
        >
          Switch library
        </button>
        <div className="navigation" onKeyDown={move}>
          <div hidden={settings}>
            <h2>{result ? "Results" : "Browse"}</h2>
            {result ? results(result) : <ul aria-label="Pages">{tree("")}</ul>}
            {root?.nodes.length === 0 && !result && (
              <p>Empty library. Choose another library to browse.</p>
            )}
          </div>
        </div>
        <button
          onClick={() => {
            store.showSettings(!settings);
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
        {offline && <p role="alert">Offline. Reconnect to use library actions.</p>}
        {current?.error && <p role="alert">{current.error}</p>}
        {store.kept && <p role="status">Unsaved text is kept while this window is open.</p>}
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
        <button id="omni-refresh" disabled>
          Refresh index
        </button>
      </footer>
    </div>
  );
}
