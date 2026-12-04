import assert from "node:assert/strict";
import { test } from "node:test";
import { normalizeNewlines, restoreLineEndings } from "./lineEndings.ts";

test("an unchanged all-CRLF document stays byte-identical", () => {
  const original = "alpha\r\nbeta\r\ngamma\r\n";
  assert.equal(restoreLineEndings(original, normalizeNewlines(original)), original);
});

test("an unchanged mixed document stays byte-identical", () => {
  const original = "alpha\nbeta\r\ngamma\n";
  assert.equal(restoreLineEndings(original, normalizeNewlines(original)), original);
});

test("an unchanged LF document stays byte-identical", () => {
  const original = "alpha\nbeta\n";
  assert.equal(restoreLineEndings(original, original), original);
});

test("a line inserted after a retained line takes that line's terminator", () => {
  const original = "alpha\r\nbeta\r\n";
  const edited = "alpha\ninserted\nbeta\n";
  assert.equal(restoreLineEndings(original, edited), "alpha\r\ninserted\r\nbeta\r\n");
});

test("a line inserted at the start takes the following retained terminator", () => {
  const original = "alpha\nbeta\r\n";
  const edited = "inserted\nalpha\nbeta\n";
  assert.equal(restoreLineEndings(original, edited), "inserted\nalpha\nbeta\r\n");
});

test("a deleted line leaves the retained terminators in place", () => {
  const original = "alpha\r\nbeta\r\ngamma\n";
  const edited = "alpha\ngamma\n";
  assert.equal(restoreLineEndings(original, edited), "alpha\r\ngamma\n");
});

test("a trailing line without a terminator stays unterminated", () => {
  const original = "alpha\r\nbeta";
  assert.equal(restoreLineEndings(original, "alpha\nbeta"), original);
  assert.equal(restoreLineEndings(original, "alpha\nbeta!"), "alpha\r\nbeta!");
});

test("appending one character keeps every original CRLF", () => {
  const original = "---\r\ntitle: One\r\n---\r\n# Section\r\nsecond line\r\n";
  const edited = "---\ntitle: One\n---\n# Section\nsecond line\n!";
  const saved = restoreLineEndings(original, edited);
  assert.equal(saved, `${original}!`);
  assert.equal(saved.split("\r\n").length - 1, 5);
  assert.equal(saved.slice(0, original.indexOf("# Section")), original.slice(0, original.indexOf("# Section")));
});

test("appending one character keeps CRLF body lines under an LF header", () => {
  const original = "---\ntitle: One\nx-kept: yes\n---\n# Section\r\nsecond line\r\n";
  const edited = "---\ntitle: One\nx-kept: yes\n---\n# Section\nsecond line\n!";
  const saved = restoreLineEndings(original, edited);
  assert.equal(saved, `${original}!`);
  assert.equal(saved.indexOf("x-kept: yes\n"), original.indexOf("x-kept: yes\n"));
  assert.ok(saved.includes("# Section\r\nsecond line\r\n!"));
});
