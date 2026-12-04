/** One document line and the terminator bytes that followed it. An empty terminator is a trailing line. */
interface Line {
  content: string;
  terminator: string;
}

/** Browser textarea values use LF. Compare that view with the accepted bytes. */
export function normalizeNewlines(text: string): string {
  return text.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
}

/** Split `text` without rewriting a `\n`, `\r`, or `\r\n` terminator. */
function splitLines(text: string): Line[] {
  const lines: Line[] = [];
  let start = 0;
  while (start < text.length) {
    let end = start;
    while (end < text.length && text[end] !== "\n" && text[end] !== "\r") end += 1;
    let terminator = "";
    if (text.startsWith("\r\n", end)) terminator = "\r\n";
    else if (end < text.length) terminator = text[end];
    lines.push({ content: text.slice(start, end), terminator });
    if (terminator === "") break;
    start = end + terminator.length;
  }
  return lines;
}

/** Pair edited lines with the original lines whose content is unchanged, in order. */
function retainedSources(source: Line[], edited: Line[]): Array<number | null> {
  const rows = source.length;
  const columns = edited.length;
  const score: number[][] = Array.from({ length: rows + 1 }, () => Array(columns + 1).fill(0));
  for (let row = rows - 1; row >= 0; row -= 1) {
    for (let column = columns - 1; column >= 0; column -= 1) {
      score[row][column] =
        source[row].content === edited[column].content
          ? score[row + 1][column + 1] + 1
          : Math.max(score[row + 1][column], score[row][column + 1]);
    }
  }
  const matched: Array<number | null> = Array(columns).fill(null);
  let row = 0;
  let column = 0;
  while (row < rows && column < columns) {
    if (source[row].content === edited[column].content) {
      matched[column] = row;
      row += 1;
      column += 1;
    } else if (score[row + 1][column] >= score[row][column + 1]) row += 1;
    else column += 1;
  }
  return matched;
}

/** A typed line uses the terminator of the retained line before it, or after it at the start. */
function inheritedTerminator(source: Line[], matched: Array<number | null>, index: number): string {
  for (let column = index - 1; column >= 0; column -= 1) {
    const at = matched[column];
    if (at !== null) return source[at].terminator;
  }
  for (let column = index + 1; column < matched.length; column += 1) {
    const at = matched[column];
    if (at !== null) return source[at].terminator;
  }
  return source[0]?.terminator ?? "\n";
}

/**
 * Put the accepted terminators back on lines the editor still shows.
 * A line the browser added takes the neighboring retained terminator when that line has one.
 * An unchanged view returns the accepted bytes.
 */
export function restoreLineEndings(original: string, edited: string): string {
  if (normalizeNewlines(original) === edited) return original;
  const source = splitLines(original);
  const view = splitLines(edited);
  const matched = retainedSources(source, view);
  let restored = "";
  for (let index = 0; index < view.length; index += 1) {
    const at = matched[index];
    if (at !== null) {
      restored += source[at].content + source[at].terminator;
      continue;
    }
    const terminator =
      view[index].terminator === "" ? "" : inheritedTerminator(source, matched, index);
    restored += view[index].content + terminator;
  }
  return restored;
}
