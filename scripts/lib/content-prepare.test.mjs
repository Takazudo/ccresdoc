import assert from "node:assert/strict";
import test from "node:test";
import {
  CATEGORY_NAV_ENTRY,
  ORDINARY_ENTRY,
  assertRepresentations,
  categoryNavMarkup,
  parseContentPrepare,
  parseContentPrepareLines,
} from "./content-prepare.mjs";

const line = (entry, representation, compiles = 1) =>
  `[zfb-timing] content-prepare: source=dev entry=${entry} compiles=${compiles}${representation ? ` representation=${representation}` : ""}`;
const BETA_LANDING = "docs/beta-docs/index";
// Every expected entry present and static, then the cases under test appended.
const prepared = (...lines) => parseContentPrepareLines(lines);
const withBeta = (...lines) => prepared(line(BETA_LANDING, "static"), ...lines);

test("parses the 8.3.0 line and keeps every field", () => {
  assert.deepEqual(parseContentPrepare(line(ORDINARY_ENTRY, "static", 7)), { source: "dev", entry: ORDINARY_ENTRY, compiles: 7, representation: "static" });
  assert.equal(parseContentPrepare(line(ORDINARY_ENTRY, null)).representation, null);
  assert.equal(parseContentPrepare(`${line(ORDINARY_ENTRY, "static")} ms=12`).representation, "static");
  assert.equal(parseContentPrepare("[zfb-timing] content-fast-path: rebundle=skipped documents=3"), null);
});

test("accepts the observed representations for the ordinary page and the CategoryNav landing", () => {
  const observed = assertRepresentations(prepared(line(BETA_LANDING, "static", 5), line(ORDINARY_ENTRY, "static", 4), line(CATEGORY_NAV_ENTRY, "static", 6)));
  assert.deepEqual(observed[ORDINARY_ENTRY], { representation: "static", lines: 1, compiles: [4] });
  assert.deepEqual(observed[CATEGORY_NAV_ENTRY], { representation: "static", lines: 1, compiles: [6] });
});

test("a token for another entry does not satisfy an expected entry", () => {
  assert.throws(
    () => assertRepresentations(prepared(line(BETA_LANDING, "static"), line(CATEGORY_NAV_ENTRY, "static"))),
    /docs\/alpha-notes\/skills\/edited\/index was not prepared in this phase \(prepared: docs\/beta-docs\/index=static/,
  );
});

test("a missing token fails", () => {
  assert.throws(() => assertRepresentations(withBeta(line(ORDINARY_ENTRY, null), line(CATEGORY_NAV_ENTRY, "static"))), /without a representation token/);
});

test("a failed preparation fails", () => {
  assert.throws(() => assertRepresentations(withBeta(line(ORDINARY_ENTRY, "failed"), line(CATEGORY_NAV_ENTRY, "static"))), /representation=failed, expected static/);
});

test("a swapped value fails for either entry", () => {
  assert.throws(() => assertRepresentations(withBeta(line(ORDINARY_ENTRY, "executable"), line(CATEGORY_NAV_ENTRY, "static"))), /edited\/index took representation=executable/);
  assert.throws(() => assertRepresentations(withBeta(line(ORDINARY_ENTRY, "static"), line(CATEGORY_NAV_ENTRY, "executable"))), /alpha-notes\/index took representation=executable/);
  assert.throws(
    () => assertRepresentations(prepared(line(ORDINARY_ENTRY, "static"), line(CATEGORY_NAV_ENTRY, "static")), { [CATEGORY_NAV_ENTRY]: "executable" }),
    /took representation=static, expected executable/,
  );
});

test("a later conflicting line for the same entry fails", () => {
  assert.throws(
    () => assertRepresentations(withBeta(line(ORDINARY_ENTRY, "static"), line(CATEGORY_NAV_ENTRY, "static"), line(ORDINARY_ENTRY, "executable", 3))),
    /expected static/,
  );
});

test("a failed or token-less third rewritten landing fails", () => {
  const alpha = [line(ORDINARY_ENTRY, "static"), line(CATEGORY_NAV_ENTRY, "static")];
  assert.throws(() => assertRepresentations(prepared(line(BETA_LANDING, "failed"), ...alpha)), /beta-docs\/index took representation=failed/);
  assert.throws(() => assertRepresentations(prepared(line(BETA_LANDING, null), ...alpha)), /beta-docs\/index was prepared without a representation token/);
});

test("an entry that was only a cache hit (no line) fails", () => {
  assert.throws(() => assertRepresentations([]), /was not prepared in this phase \(prepared: none\)/);
});

test("categoryNavMarkup returns only the nav inside the mount's marker div", () => {
  const body = `<nav id="sidebar"><a href="/docs/alpha-notes/skills/">side</a></nav><div data-ccresdoc-source="alpha-notes" data-ccresdoc-generation="g"><p>Alpha</p><nav class="grid"><a href="/docs/alpha-notes/skills/">skills</a></nav></div><nav data-doc-pager="true"></nav>`;
  assert.equal(categoryNavMarkup(body, "alpha-notes"), `<nav class="grid"><a href="/docs/alpha-notes/skills/">skills</a></nav>`);
  assert.equal(categoryNavMarkup(body, "beta-docs"), "");
  assert.equal(categoryNavMarkup(`<div data-ccresdoc-source="alpha-notes"></div>`, "alpha-notes"), "");
  // The appended self-closing marker, or an empty marker div, must not borrow the pager nav.
  assert.equal(categoryNavMarkup(`<div data-ccresdoc-source="alpha-notes" data-ccresdoc-generation="g" /><nav data-doc-pager="true"><a href="/docs/alpha-notes/skills/">n</a></nav>`, "alpha-notes"), "");
  assert.equal(categoryNavMarkup(`<div data-ccresdoc-source="alpha-notes"><p>A</p></div><nav data-doc-pager="true"><a href="/docs/alpha-notes/skills/">n</a></nav>`, "alpha-notes"), "");
});
