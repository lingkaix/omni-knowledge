import { type ReactNode, useEffect, useRef, useState } from 'react';
import { Button, Input, Label, TextField } from 'react-aria-components';
import {
  isKnowledgeVersionConflict,
  type KnowledgeClient,
  type KnowledgeNode,
  type KnowledgeRead,
} from './client';
import { allowEdit, allowImport } from './capabilities';
import {
  delimiterChange,
  openAccepted,
  reconstructDraft,
  rememberDraft,
  type DraftMark,
} from './lineEndings';
import './knowledge.css';

/** Host slots. The package does not know what the host renders here. */
export interface KnowledgeExtensions {
  header?: ReactNode;
  node?: (node: KnowledgeNode) => ReactNode;
  /** Fragment id for the whole row, so a host citation includes the title and the slot. */
  rowId?: (node: KnowledgeNode) => string | undefined;
}

export interface KnowledgeBrowserProps {
  client: KnowledgeClient;
  parentId: string | null;
  extensions?: KnowledgeExtensions;
  /**
   * Current library boundary. A changed non-null value clears ordinary browser state and
   * keeps an interrupted edit only for the root where that edit began.
   */
  rootId?: string | null;
  /** Host-owned generation counter advanced synchronously at the library boundary. */
  rootGeneration?: { current: number };
}

interface Listed {
  node: KnowledgeNode;
  snippet?: string;
}

/** Editing state owned by one root and page. The map holding it is memory-only. */
interface DraftSession {
  selected: KnowledgeRead;
  draft: string;
  styles: string[];
  history: DraftMark[];
  endingsHold: boolean;
}

function draftSessionKey(rootId: string, nodeId: string): string {
  return `${rootId}\0${nodeId}`;
}

/** Phone width matches the shell break. Absent matchMedia stays desktop so jsdom does too. */
function usePhoneLayout(): boolean {
  const [phone, setPhone] = useState(false);
  useEffect(() => {
    if (typeof matchMedia !== 'function') return;
    const query = matchMedia('(max-width: 799px)');
    const apply = () => setPhone(query.matches);
    apply();
    query.addEventListener('change', apply);
    return () => query.removeEventListener('change', apply);
  }, []);
  return phone;
}

function isImage(mediaType: string): boolean {
  return mediaType.startsWith('image/');
}

function isPdf(mediaType: string): boolean {
  return mediaType === 'application/pdf';
}

/** An accepted History revision. Raw and ungoverned reads stay at version `0`. */
function acceptedRevision(version: string): boolean {
  return /^[0-9a-f]{40}$/.test(version);
}

/** Project exact read facts into display rows without lifecycle fallback or invention. */
function pageFactRows(read: KnowledgeRead): Array<[string, string]> {
  const facts = read.facts;
  if (!facts) {
    return read.label === 'ungoverned_source' ? [['label', 'ungoverned_source']] : [];
  }
  const rows: Array<[string, string]> = [
    ['type', facts.type],
    ['title', facts.title],
    ['openkit_status', facts.openkitStatus],
    ['status', facts.status],
    ['review_state', facts.reviewState],
    ['sensitivity', facts.sensitivity],
    ['freshness', facts.freshness],
    ['validity', facts.validity],
    ['eligible', String(facts.eligible)],
  ];
  if (facts.staleAfter !== undefined) rows.push(['stale_after', facts.staleAfter]);
  if (facts.staleAfterExpired !== undefined) {
    rows.push(['stale_after_expired', String(facts.staleAfterExpired)]);
  }
  if (facts.validUntilEvent !== undefined) {
    rows.push(['valid_until_event', facts.validUntilEvent]);
  }
  if (facts.eventFired !== undefined) rows.push(['event_fired', String(facts.eventFired)]);
  if (facts.reviewBy !== undefined) rows.push(['review_by', facts.reviewBy]);
  if (facts.staleReview !== undefined) rows.push(['stale_review', String(facts.staleReview)]);
  if (facts.supersedes.length > 0) rows.push(['supersedes', facts.supersedes.join(', ')]);
  if (facts.supersededBy.length > 0) {
    rows.push(['superseded_by', facts.supersededBy.join(', ')]);
  }
  return rows;
}

/**
 * Shared knowledge browser.
 * Necessity: OpenKit and omni need one browse, search, preview, edit, and import surface.
 * Ablation: copying the screen into each host drifts, and governance would leak into the layout.
 */
export function KnowledgeBrowser({
  client,
  parentId,
  extensions,
  rootId = null,
  rootGeneration: sharedRootGeneration,
}: KnowledgeBrowserProps) {
  const phone = usePhoneLayout();
  const [folderId, setFolderId] = useState<string | null>(parentId);
  const [rows, setRows] = useState<Listed[]>([]);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [selected, setSelected] = useState<KnowledgeRead | null>(null);
  const [query, setQuery] = useState('');
  const [searchQuery, setSearchQuery] = useState<string | null>(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState('');
  const [styles, setStyles] = useState<string[]>([]);
  const [history, setHistory] = useState<DraftMark[]>([]);
  const [endingsHold, setEndingsHold] = useState(false);
  const [conflict, setConflict] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const draftSessions = useRef(new Map<string, DraftSession>());
  const localRootGeneration = useRef(0);
  const rootGeneration = sharedRootGeneration ?? localRootGeneration;
  const [activeRoot, setActiveRoot] = useState<string | null>(rootId);

  if (rootId !== activeRoot) {
    if (!sharedRootGeneration) rootGeneration.current += 1;
    if (activeRoot !== null && editing && selected) {
      draftSessions.current.set(draftSessionKey(activeRoot, selected.node.id), {
        selected,
        draft,
        styles,
        history,
        endingsHold,
      });
    }
    setFolderId(parentId);
    setRows([]);
    setNextCursor(null);
    setLoadError(null);
    setSelected(null);
    setQuery('');
    setSearchQuery(null);
    setSearchOpen(false);
    setEditing(false);
    setDraft('');
    setStyles([]);
    setHistory([]);
    setEndingsHold(false);
    setConflict(null);
    setStatus(null);
    setActiveRoot(rootId);
  }

  useEffect(() => {
    setFolderId(parentId);
  }, [parentId]);

  useEffect(() => {
    let cancelled = false;
    const generation = rootGeneration.current;
    void client
      .list(folderId)
      .then((page) => {
        if (cancelled || generation !== rootGeneration.current) return;
        setSearchQuery(null);
        setRows(page.nodes.map((node) => ({ node })));
        setNextCursor(page.nextCursor);
        setLoadError(null);
      })
      .catch(() => {
        if (!cancelled && generation === rootGeneration.current) {
          setLoadError('Could not load this folder.');
        }
      });
    return () => {
      cancelled = true;
    };
  }, [client, folderId, rootId]);

  async function openNode(node: KnowledgeNode) {
    if (node.kind === 'folder') {
      setSelected(null);
      setEditing(false);
      setFolderId(node.id);
      return;
    }
    const generation = rootGeneration.current;
    try {
      const read = await client.read(node.id);
      if (generation !== rootGeneration.current) return;
      const sessionKey = rootId === null ? null : draftSessionKey(rootId, node.id);
      const session = sessionKey === null ? undefined : draftSessions.current.get(sessionKey);
      if (sessionKey !== null && session !== undefined) {
        draftSessions.current.delete(sessionKey);
        setSelected(session.selected);
        setDraft(session.draft);
        setStyles(session.styles);
        setHistory(session.history);
        setEndingsHold(session.endingsHold);
        setEditing(true);
      } else {
        const opened = openAccepted(read.body ?? '');
        setSelected(read);
        setDraft(opened.draft);
        setStyles(opened.styles);
        setHistory(rememberDraft([], opened));
        setEndingsHold(false);
        setEditing(false);
      }
      setConflict(null);
      setStatus(null);
    } catch {
      if (generation === rootGeneration.current) setStatus('Could not open that page.');
    }
  }

  async function loadEarlier() {
    if (!nextCursor) return;
    const generation = rootGeneration.current;
    try {
      if (searchQuery) {
        const page = await client.search(searchQuery, nextCursor);
        if (generation !== rootGeneration.current) return;
        setRows((current) => [
          ...current,
          ...page.nodes.map((hit) => ({ node: hit.node, snippet: hit.snippet })),
        ]);
        setNextCursor(page.nextCursor);
      } else {
        const page = await client.list(folderId, nextCursor);
        if (generation !== rootGeneration.current) return;
        setRows((current) => [...current, ...page.nodes.map((node) => ({ node }))]);
        setNextCursor(page.nextCursor);
      }
    } catch {
      if (generation === rootGeneration.current) setStatus('Could not load earlier records.');
    }
  }

  async function submitSearch() {
    const text = query.trim();
    if (!text) return;
    const generation = rootGeneration.current;
    try {
      const page = await client.search(text);
      if (generation !== rootGeneration.current) return;
      setSearchQuery(text);
      setRows(page.nodes.map((hit) => ({ node: hit.node, snippet: hit.snippet })));
      setNextCursor(page.nextCursor);
      setSelected(null);
      setLoadError(null);
    } catch {
      if (generation === rootGeneration.current) setStatus('Could not search.');
    }
  }

  async function save() {
    if (!selected) return;
    setConflict(null);
    const body = reconstructDraft(draft, styles);
    if (endingsHold || body === null) {
      setStatus('Could not keep the line endings.');
      return;
    }
    const generation = rootGeneration.current;
    try {
      await client.saveText(selected.node.id, body, selected.version);
      if (generation !== rootGeneration.current) return;
      let fresh: KnowledgeRead;
      try {
        fresh = await client.read(selected.node.id);
      } catch {
        if (generation !== rootGeneration.current) return;
        setSelected(null);
        setEditing(false);
        setStatus('Saved, but the new revision is not readable.');
        return;
      }
      if (generation !== rootGeneration.current) return;
      if (fresh.body === null) {
        setSelected(null);
        setEditing(false);
        setStatus('Saved, but the new revision is not readable.');
        return;
      }
      const opened = openAccepted(fresh.body);
      setDraft(opened.draft);
      setStyles(opened.styles);
      setHistory(rememberDraft([], opened));
      setSelected(fresh);
      setEditing(false);
      if (rootId !== null) {
        draftSessions.current.delete(draftSessionKey(rootId, selected.node.id));
      }
      setStatus(null);
    } catch (error) {
      if (generation !== rootGeneration.current) return;
      if (isKnowledgeVersionConflict(error)) {
        setConflict(error.currentVersion);
        return;
      }
      setStatus('Could not save this page.');
    }
  }

  async function importChosen(file: File) {
    const generation = rootGeneration.current;
    try {
      const node = await client.importFile(folderId, file);
      if (generation !== rootGeneration.current) return;
      const destination = node.parentId ?? null;
      setSelected(null);
      setEditing(false);
      setSearchQuery(null);
      setFolderId(destination);
      if (destination === folderId) {
        const page = await client.list(destination);
        if (generation !== rootGeneration.current) return;
        setRows(page.nodes.map((item) => ({ node: item })));
        setNextCursor(page.nextCursor);
      }
      setStatus(null);
    } catch {
      if (generation === rootGeneration.current) setStatus('Could not import that file.');
    }
  }

  const showSearch = !phone || searchOpen;
  const reading = phone && selected !== null;
  const layoutClass = [
    'knowledge-ui',
    phone ? 'knowledge-ui-phone' : '',
    reading ? 'knowledge-ui-reading' : '',
  ]
    .filter(Boolean)
    .join(' ');

  return (
    <div className={layoutClass}>
      <div className="knowledge-ui-list">
        {extensions?.header}
        {phone ? <Button onPress={() => setSearchOpen((open) => !open)}>Search</Button> : null}
        {showSearch ? (
          <form
            onSubmit={(event) => {
              event.preventDefault();
              void submitSearch();
            }}
          >
            <TextField value={query} onChange={setQuery}>
              <Label>Search</Label>
              <Input />
            </TextField>
            <Button type="submit">Search pages</Button>
          </form>
        ) : null}
        {allowImport ? (
          <label>
            Import file
            <input
              aria-label="Import file"
              type="file"
              onChange={(event) => {
                const input = event.currentTarget;
                const file = input.files?.[0];
                input.value = '';
                if (file) void importChosen(file);
              }}
            />
          </label>
        ) : null}
        {loadError ? <p className="knowledge-ui-status">{loadError}</p> : null}
        <ul aria-label="Pages">
          {rows.map((row) => (
            <li
              key={row.node.id}
              id={extensions?.rowId?.(row.node)}
              tabIndex={extensions?.rowId ? -1 : undefined}
              className="knowledge-ui-row"
            >
              <button
                type="button"
                className="knowledge-ui-title"
                data-node-id={row.node.kind === 'folder' ? undefined : row.node.id}
                onClick={() => void openNode(row.node)}
              >
                {row.node.title}
              </button>
              {row.node.updatedAt ? (
                <time dateTime={row.node.updatedAt}>
                  {new Date(row.node.updatedAt).toLocaleString()}
                </time>
              ) : null}
              {row.snippet ? <p className="knowledge-ui-snippet">{row.snippet}</p> : null}
              {extensions?.node?.(row.node)}
            </li>
          ))}
        </ul>
        {nextCursor ? <Button onPress={() => void loadEarlier()}>Load earlier</Button> : null}
        {folderId !== parentId ? (
          <Button
            onPress={() => {
              setFolderId(parentId);
              setSelected(null);
            }}
          >
            Back
          </Button>
        ) : null}
      </div>
      <div className="knowledge-ui-preview">
        {reading ? (
          <Button
            onPress={() => {
              setSelected(null);
              setEditing(false);
            }}
          >
            Back
          </Button>
        ) : null}
        {selected ? (
          <article aria-label="Preview">
            <h2>{selected.node.title}</h2>
            {isImage(selected.node.mediaType) && selected.contentUrl ? (
              <img alt={selected.node.title} src={selected.contentUrl} />
            ) : null}
            {isPdf(selected.node.mediaType) && selected.contentUrl ? (
              <a className="knowledge-ui-download" href={selected.contentUrl}>
                Download
              </a>
            ) : null}
            {reading && extensions?.node ? (
              extensions.node(selected.node)
            ) : !isImage(selected.node.mediaType) &&
              !isPdf(selected.node.mediaType) &&
              selected.body !== null ? (
              <div className="knowledge-ui-document">
                <div className="knowledge-ui-body">
                  <p>{selected.body}</p>
                </div>
                {pageFactRows(selected).length > 0 ? (
                  <aside className="knowledge-ui-facts" aria-label="Page facts">
                    <dl>
                      {pageFactRows(selected).map(([name, value]) => (
                        <div key={name}>
                          <dt>{name}</dt>
                          <dd>{value}</dd>
                        </div>
                      ))}
                    </dl>
                  </aside>
                ) : null}
              </div>
            ) : null}
            {allowEdit &&
            selected.body !== null &&
            acceptedRevision(selected.version) &&
            selected.facts?.eligible === true &&
            !isImage(selected.node.mediaType) &&
            !isPdf(selected.node.mediaType) ? (
              editing ? (
                <div>
                  <label>
                    Page body
                    <textarea
                      aria-label="Page body"
                      value={draft}
                      onChange={(event) => {
                        const next = event.currentTarget.value;
                        const caret = event.currentTarget.selectionEnd;
                        const native = event.nativeEvent;
                        const inputType =
                          'inputType' in native && typeof native.inputType === 'string'
                            ? native.inputType
                            : '';
                        setDraft(next);
                        if (typeof caret !== 'number') {
                          setEndingsHold(true);
                          setStyles([]);
                          setStatus('Could not keep the line endings.');
                          return;
                        }
                        const changed = delimiterChange(
                          history,
                          { draft, styles },
                          next,
                          caret,
                          inputType,
                        );
                        if (changed.styles === null) {
                          setEndingsHold(true);
                          setStyles([]);
                          setStatus('Could not keep the line endings.');
                          return;
                        }
                        setStyles(changed.styles);
                        setHistory(changed.history);
                      }}
                    />
                  </label>
                  <Button onPress={() => void save()}>Save</Button>
                </div>
              ) : (
                <Button onPress={() => setEditing(true)}>Edit</Button>
              )
            ) : null}
            {conflict ? (
              <p className="knowledge-ui-conflict" role="alert">
                This page changed. Current version {conflict}.
              </p>
            ) : null}
          </article>
        ) : null}
        {status ? <p className="knowledge-ui-status">{status}</p> : null}
      </div>
    </div>
  );
}
