/** One accepted terminator for each LF the editor shows, in document order. */
export interface AcceptedView {
  draft: string;
  styles: string[];
}

/**
 * The editing view folds CRLF to LF and leaves a lone CR as a character.
 * `styles` has one entry per LF, the terminator that produced it.
 */
export function openAccepted(accepted: string): AcceptedView {
  const styles: string[] = [];
  let draft = "";
  for (let index = 0; index < accepted.length; index += 1) {
    if (accepted.startsWith("\r\n", index)) {
      draft += "\n";
      styles.push("\r\n");
      index += 1;
    } else {
      const character = accepted[index] ?? "";
      draft += character;
      if (character === "\n") styles.push("\n");
    }
  }
  return { draft, styles };
}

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
): string[] {
  let suffix = next.length - caret;
  if (suffix < 0) suffix = 0;
  if (suffix > previous.length) suffix = previous.length;
  const cap = Math.min(caret, previous.length - suffix);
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

/**
 * Put `styles[k]` back in place of the k-th LF.
 * Returns null when the list does not describe this draft exactly.
 */
export function reconstructDraft(draft: string, styles: readonly string[]): string | null {
  const breaks = countNewlines(draft, 0, draft.length);
  if (styles.length !== breaks) return null;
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
  if (rebuilt.replace(/\r\n/g, "\n") !== draft) return null;
  return rebuilt;
}
