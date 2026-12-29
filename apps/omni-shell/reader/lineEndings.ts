/** One accepted terminator for each LF the editor shows, in document order. */
export interface AcceptedView {
  draft: string;
  styles: string[];
}

/**
 * The textarea folds CRLF and lone CR to LF. Record each original terminator.
 * `styles` has one entry per LF, the terminator that produced it.
 */
export function openAccepted(accepted: string): AcceptedView {
  const styles: string[] = [];
  const draft = accepted.replace(/\r\n?|\n/g, (ending) => {
    styles.push(ending);
    return "\n";
  });
  return { draft, styles };
}

/** Count displayed line breaks inside a half-open UTF-16 range. */
function countNewlines(text: string, from: number, to: number): number {
  let count = 0;
  for (let index = from; index < to; index += 1) {
    if (text[index] === "\n") count += 1;
  }
  return count;
}

/**
 * Apply one textarea splice to the terminator list.
 * `caret` is selectionEnd after the change. The unchanged suffix is
 * `next.length - caret`, and the common prefix stops at that suffix.
 * A new break takes the nearest retained style before it, or after it.
 */
export function applyDelimiterEdit(
  styles: readonly string[],
  previous: string,
  next: string,
  caret: number,
  start?: number,
): string[] {
  let suffix = next.length - caret;
  if (suffix < 0) suffix = 0;
  if (suffix > previous.length) suffix = previous.length;
  const cap = Math.min(start ?? caret, caret, previous.length - suffix);
  let prefix = 0;
  while (prefix < cap && previous[prefix] === next[prefix]) prefix += 1;
  const deleteEnd = previous.length - suffix;
  const before = countNewlines(previous, 0, prefix);
  const removed = countNewlines(previous, prefix, deleteEnd);
  const added = countNewlines(next, prefix, caret);
  const retained = styles.slice(0, before).concat(styles.slice(before + removed));
  const style = retained[before - 1] ?? retained[before] ?? "\n";
  const created = Array.from({ length: added }, () => style);
  return retained.slice(0, before).concat(created, retained.slice(before));
}

/** One textarea value and the delimiter styles that belonged to it. */
export interface DraftMark {
  draft: string;
  styles: string[];
}

/** Undo can replay any of the last 100 drafts. Older marks are dropped. */
export const DRAFT_HISTORY_LIMIT = 100;

/** Append one mark and keep the newest `DRAFT_HISTORY_LIMIT` entries. */
export function rememberDraft(history: readonly DraftMark[], mark: DraftMark): DraftMark[] {
  const next = history.concat([{ draft: mark.draft, styles: mark.styles.slice() }]);
  return next.length > DRAFT_HISTORY_LIMIT ? next.slice(next.length - DRAFT_HISTORY_LIMIT) : next;
}

/** The newest history entry whose draft text is exactly `draft`. */
export function recallDraft(history: readonly DraftMark[], draft: string): string[] | null {
  for (let index = history.length - 1; index >= 0; index -= 1) {
    if (history[index]?.draft === draft) return history[index].styles.slice();
  }
  return null;
}

/**
 * Use the pre-input selection to distinguish a replacement from a shared prefix.
 * Restore a prior mark only for history. Ambiguous normalized text must not pick a delimiter.
 * Undo and redo with no matching draft return null styles and leave history unchanged.
 */
export function delimiterChange(
  history: readonly DraftMark[],
  previous: DraftMark,
  next: string,
  caret: number,
  inputType: string,
  selection?: readonly [number, number],
): { styles: string[] | null; history: DraftMark[] } {
  const refused = { styles: null, history: history.slice() };
  if (inputType === "historyUndo" || inputType === "historyRedo") {
    const styles = recallDraft(history, next);
    if (
      !styles ||
      history.some(
        (mark) =>
          mark.draft === next &&
          (mark.styles.length !== styles.length || mark.styles.some((s, i) => s !== styles[i])),
      )
    )
      return refused;
    return { styles, history: rememberDraft(history, { draft: next, styles }) };
  }
  const end = previous.draft.length - (next.length - caret);
  if (caret < 0 || caret > next.length || end < 0 || previous.draft.slice(end) !== next.slice(caret))
    return refused;
  if (
    selection &&
    selection[0] !== selection[1] &&
    (end !== selection[1] ||
      caret < selection[0] ||
      next.slice(0, selection[0]) !== previous.draft.slice(0, selection[0]))
  )
    return refused;
  const styles = applyDelimiterEdit(previous.styles, previous.draft, next, caret, selection?.[0]);
  if (reconstructDraft(next, styles) === null) return refused;
  return { styles, history: rememberDraft(history, { draft: next, styles }) };
}

/**
 * Put `styles[k]` back in place of the k-th LF.
 * Returns null when the list does not describe this draft exactly.
 */
export function reconstructDraft(draft: string, styles: readonly string[]): string | null {
  const breaks = countNewlines(draft, 0, draft.length);
  if (styles.length !== breaks || styles.some((s) => !["\n", "\r", "\r\n"].includes(s))) return null;
  let rebuilt = "";
  let style = 0;
  for (let index = 0; index < draft.length; index += 1) {
    if (draft[index] === "\n") {
      rebuilt += styles[style] ?? "";
      style += 1;
    } else {
      rebuilt += draft[index] ?? "";
    }
  }
  if (rebuilt.replace(/\r\n?/g, "\n") !== draft) return null;
  return rebuilt;
}
