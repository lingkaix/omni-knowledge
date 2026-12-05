import assert from "node:assert/strict";
import { test } from "node:test";
import {
  applyDelimiterEdit,
  delimiterChange,
  openAccepted,
  recallDraft,
  reconstructDraft,
  rememberDraft,
  type AcceptedView,
  type DraftMark,
} from "./lineEndings.ts";

function edit(view: AcceptedView, next: string, caret: number): AcceptedView {
  return {
    draft: next,
    styles: applyDelimiterEdit(view.styles, view.draft, next, caret),
  };
}

function saved(view: AcceptedView): string | null {
  const body = reconstructDraft(view.draft, view.styles);
  if (body !== null) assert.equal(body.replace(/\r\n/g, "\n"), view.draft);
  return body;
}

test("an unchanged all-CRLF document stays byte-identical", () => {
  const original = "alpha\r\nbeta\r\ngamma\r\n";
  assert.equal(saved(openAccepted(original)), original);
});

test("an unchanged mixed document stays byte-identical", () => {
  const original = "alpha\nbeta\r\ngamma\n";
  assert.equal(saved(openAccepted(original)), original);
});

test("an unchanged LF document stays byte-identical", () => {
  const original = "alpha\nbeta\n";
  assert.equal(saved(openAccepted(original)), original);
});

test("a line inserted after a retained line takes that line's terminator", () => {
  const view = openAccepted("alpha\r\nbeta\r\n");
  const next = "alpha\ninserted\nbeta\n";
  assert.equal(saved(edit(view, next, "alpha\ninserted\n".length)), "alpha\r\ninserted\r\nbeta\r\n");
});

test("a line inserted at the start takes the following retained terminator", () => {
  const view = openAccepted("alpha\nbeta\r\n");
  const next = "inserted\nalpha\nbeta\n";
  assert.equal(saved(edit(view, next, "inserted\n".length)), "inserted\nalpha\nbeta\r\n");
});

test("a deleted line leaves the retained terminators in place", () => {
  const view = openAccepted("alpha\r\nbeta\r\ngamma\n");
  const next = "alpha\ngamma\n";
  assert.equal(saved(edit(view, next, "alpha\n".length)), "alpha\r\ngamma\n");
});

test("a trailing line without a terminator stays unterminated", () => {
  const original = "alpha\r\nbeta";
  const view = openAccepted(original);
  assert.equal(saved(view), original);
  const next = `${view.draft}!`;
  assert.equal(saved(edit(view, next, next.length)), "alpha\r\nbeta!");
});

test("appending one character keeps every original CRLF", () => {
  const original = "---\r\ntitle: One\r\n---\r\n# Section\r\nsecond line\r\n";
  const view = openAccepted(original);
  const next = `${view.draft}!`;
  const body = saved(edit(view, next, next.length));
  assert.equal(body, `${original}!`);
  assert.equal(body?.split("\r\n").length, 6);
  assert.equal(body?.slice(0, original.indexOf("# Section")), original.slice(0, original.indexOf("# Section")));
});

test("appending one character keeps CRLF body lines under an LF header", () => {
  const original = "---\ntitle: One\nx-kept: yes\n---\n# Section\r\nsecond line\r\n";
  const view = openAccepted(original);
  const next = `${view.draft}!`;
  const body = saved(edit(view, next, next.length));
  assert.equal(body, `${original}!`);
  assert.equal(body?.indexOf("x-kept: yes\n"), original.indexOf("x-kept: yes\n"));
  assert.ok(body?.includes("# Section\r\nsecond line\r\n!"));
});

test("a new line after an unterminated final line keeps the new break", () => {
  const view = openAccepted("# Section\r\nsecond line");
  const next = `${view.draft}\nthird line`;
  assert.equal(saved(edit(view, next, next.length)), "# Section\r\nsecond line\r\nthird line");
});

test("deleting the final delimiter leaves the last line unterminated", () => {
  const view = openAccepted("# Section\r\nsecond line\r\n");
  const next = view.draft.slice(0, -1);
  assert.equal(saved(edit(view, next, next.length)), "# Section\r\nsecond line");
});

test("deleting the first of two identical lines keeps the survivor's delimiter", () => {
  const view = openAccepted("repeat\nrepeat\r\n");
  const next = "repeat\n";
  assert.equal(saved(edit(view, next, 0)), "repeat\r\n");
});

test("deleting the first identical line inside a page keeps the later CRLF", () => {
  const original = "# Section\r\nrepeat\nrepeat\r\nthird line\r\n";
  const view = openAccepted(original);
  const at = view.draft.indexOf("repeat\n");
  const next = view.draft.slice(0, at) + view.draft.slice(at + "repeat\n".length);
  assert.equal(saved(edit(view, next, at)), "# Section\r\nrepeat\r\nthird line\r\n");
});

test("a multiline paste in the middle of a CRLF page inherits the preceding delimiter", () => {
  const view = openAccepted("alpha\r\nbeta\r\n");
  const next = "alpha\none\ntwo\nbeta\n";
  assert.equal(saved(edit(view, next, "alpha\none\ntwo\n".length)), "alpha\r\none\r\ntwo\r\nbeta\r\n");
});

test("undoing a deletion puts the removed delimiter back", () => {
  const original = "alpha\r\nbeta\r\n";
  let view = openAccepted(original);
  view = edit(view, "alpha\n", "alpha\n".length);
  assert.equal(saved(view), "alpha\r\n");
  view = edit(view, "alpha\nbeta\n", "alpha\nbeta\n".length);
  assert.equal(saved(view), original);
});

test("a style list that does not match the draft is refused", () => {
  assert.equal(reconstructDraft("alpha\n", []), null);
  assert.equal(reconstructDraft("alpha\n", ["\n", "\n"]), null);
});

function deleteSpan(mark: DraftMark, needle: string): { next: string; caret: number } {
  const at = mark.draft.indexOf(needle);
  assert.ok(at >= 0);
  return { next: mark.draft.slice(0, at) + mark.draft.slice(at + needle.length), caret: at };
}

test("undo after deleting the LF line on a mixed page restores that LF", () => {
  const original = "# Section\r\nsecond line\nthird line\r\n";
  const opened = openAccepted(original);
  let history = rememberDraft([], opened);
  const removed = deleteSpan(opened, "second line\n");
  const deleted = delimiterChange(history, opened, removed.next, removed.caret, "deleteByCut");
  assert.ok(deleted.styles);
  assert.equal(reconstructDraft(removed.next, deleted.styles), "# Section\r\nthird line\r\n");
  history = deleted.history;
  const undone = delimiterChange(
    history,
    { draft: removed.next, styles: deleted.styles },
    opened.draft,
    removed.caret,
    "historyUndo",
  );
  assert.ok(undone.styles);
  assert.equal(reconstructDraft(opened.draft, undone.styles), original);
  assert.equal(original.split("\r\n").length - 1, 2);
});

test("undo then redo restores each draft's own delimiters", () => {
  const original = "# Section\r\nsecond line\nthird line\r\n";
  const opened = openAccepted(original);
  let history = rememberDraft([], opened);
  const removed = deleteSpan(opened, "second line\n");
  const deleted = delimiterChange(history, opened, removed.next, removed.caret, "deleteByCut");
  assert.ok(deleted.styles);
  history = deleted.history;
  const undone = delimiterChange(
    history,
    { draft: removed.next, styles: deleted.styles },
    opened.draft,
    removed.caret,
    "historyUndo",
  );
  assert.ok(undone.styles);
  history = undone.history;
  const redone = delimiterChange(
    history,
    { draft: opened.draft, styles: undone.styles },
    removed.next,
    removed.caret,
    "historyRedo",
  );
  assert.ok(redone.styles);
  assert.equal(reconstructDraft(removed.next, redone.styles), "# Section\r\nthird line\r\n");
  assert.equal(recallDraft(history, opened.draft)?.join(","), "\r\n,\n,\r\n");
});

test("an undo outside the retained history refuses the save", () => {
  const original = openAccepted("# Section\r\nsecond line\nthird line\r\n");
  let history = rememberDraft([], original);
  for (let index = 0; index < 100; index += 1) {
    history = rememberDraft(history, { draft: `other ${index}\n`, styles: ["\n"] });
  }
  assert.equal(history.length, 100);
  assert.equal(recallDraft(history, original.draft), null);
  const undone = delimiterChange(
    history,
    history[history.length - 1] ?? original,
    original.draft,
    0,
    "historyUndo",
  );
  assert.equal(undone.styles, null);
  assert.deepEqual(undone.history, history);
});
