import assert from "node:assert/strict";
import manual from "../configs/manual.mjs";
import routesOff from "../configs/routes-off.mjs";
import selected from "../configs/selected.mjs";
import wholesale from "../configs/wholesale.mjs";

const names = (config) => (config.plugins ?? []).map((plugin) => plugin.name);

// zudo-doc 17's preset adds `doc-sources` and `img-src-check`. The disabled
// optional-peer features (zdtp, katex, diff) stay off the bundle graph through
// package-owned disabled gates, so no loader plugin is registered while they
// are off and the `plugins: []` configs below need no consumer stub.
assert.deepEqual(names(wholesale), [
  "@takazudo/zudo-doc/plugins/routes",
  "@takazudo/zudo-doc/plugins/doc-sources",
  "@takazudo/zudo-doc/plugins/search-index",
  "@takazudo/zudo-doc/plugins/theme-packs",
  "@takazudo/zudo-doc/plugins/img-src-check",
]);
assert.deepEqual(names(routesOff), [
  "@takazudo/zudo-doc/plugins/doc-sources",
  "@takazudo/zudo-doc/plugins/search-index",
  "@takazudo/zudo-doc/plugins/theme-packs",
  "@takazudo/zudo-doc/plugins/img-src-check",
]);
assert.deepEqual(names(selected), []);
assert.deepEqual(names(manual), []);

for (const config of [wholesale, routesOff, selected, manual]) {
  assert.equal(config.port, 4892);
  assert.equal(config.base, "/");
  assert.equal(config.trailingSlash, true);
  assert.equal(config.collections[0].name, "docs");
  assert.equal(config.collections[0].path, "src/content/docs");
  assert.equal(config.markdown.features.headingIds.strategy, "hierarchical");
}

assert.deepEqual(selected.collections, routesOff.collections);
assert.deepEqual(selected.markdown, routesOff.markdown);
assert.deepEqual(selected.resolveMarkdownLinks, routesOff.resolveMarkdownLinks);

console.log("config matrix assertions passed");
