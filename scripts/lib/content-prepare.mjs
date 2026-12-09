// Parses zfb's `[zfb-timing] content-prepare:` lines (ZFB_DEV_TIMING=1).
// zfb prints one line per prepared-cache miss that reaches the compile; a cache
// hit prints nothing. Since zfb 8.3.0 (zudo-front-builder#4986) the line ends
// with `representation=static|executable|failed`.

const LINE = /content-prepare: source=(\S+) entry=(\S+) compiles=(\d+)/;
const REPRESENTATION = /\srepresentation=(\S+)/;

// The probe's single body edit rewrites these generated entries in place.
// zfb's static shape (#4901) admits literal tags, literal props and required
// PascalCase components, so the trusted landing whose body is
// `<CategoryNav category="alpha-notes" />` is static too: CategoryNav itself
// still runs through the component map when the page renders. zfb keeps the
// executable module for imports, non-literal props/expressions and
// non-literal exports; these generated entries contain none of them.
export const ORDINARY_ENTRY = "docs/alpha-notes/skills/edited/index";
export const CATEGORY_NAV_ENTRY = "docs/alpha-notes/index";
export const EXPECTED_REPRESENTATIONS = Object.freeze({
  [ORDINARY_ENTRY]: "static",
  [CATEGORY_NAV_ENTRY]: "static",
  "docs/beta-docs/index": "static",
});

export function parseContentPrepare(line) {
  const match = LINE.exec(line);
  if (!match) return null;
  return { source: match[1], entry: match[2], compiles: Number(match[3]), representation: REPRESENTATION.exec(line)?.[1] ?? null };
}

export function parseContentPrepareLines(lines) {
  return lines.map(parseContentPrepare).filter(Boolean);
}

/**
 * Asserts that each expected entry was genuinely prepared in `preparations`
 * (one phase's lines) and that every line for it reports the expected
 * representation. Returns the observed facts; throws on any mismatch.
 */
export function assertRepresentations(preparations, expected = EXPECTED_REPRESENTATIONS) {
  const observed = {};
  for (const [entry, representation] of Object.entries(expected)) {
    const lines = preparations.filter((preparation) => preparation.entry === entry);
    if (lines.length === 0) {
      const seen = preparations.map((preparation) => `${preparation.entry}=${preparation.representation}`).join(", ") || "none";
      throw new Error(`${entry} was not prepared in this phase (prepared: ${seen})`);
    }
    for (const line of lines) {
      if (line.representation === null) {
        throw new Error(`${entry} was prepared without a representation token; zfb must be 8.3.0 or newer`);
      }
      if (line.representation !== representation) {
        throw new Error(`${entry} took representation=${line.representation}, expected ${representation}`);
      }
    }
    observed[entry] = { representation, lines: lines.length, compiles: lines.map((line) => line.compiles) };
  }
  return observed;
}

/** The CategoryNav `<nav>` inside a mount landing's generation-marker div. */
export function categoryNavMarkup(body, sourceId) {
  const start = body.indexOf(`data-ccresdoc-source="${sourceId}"`);
  if (start < 0) return "";
  const tagEnd = body.indexOf(">", start);
  if (tagEnd < 0 || body[tagEnd - 1] === "/") return "";
  const divEnd = body.indexOf("</div>", tagEnd);
  const open = body.indexOf("<nav", tagEnd);
  const close = body.indexOf("</nav>", open);
  if (open < 0 || close < 0 || divEnd < 0 || close > divEnd) return "";
  return body.slice(open, close + "</nav>".length);
}
