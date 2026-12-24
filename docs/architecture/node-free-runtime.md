# Node-free runtime

CCResDoc ships a zudo-doc site that runs without Node. Node and pnpm are used
at setup and build time only; the packaged app launches the native `zfb`
binary and nothing else. This page records why the configuration and package
layout look the way they do. The audited versions live only in
`scripts/lib/toolchain-contract.mjs`; current acceptance commands are in
[`verification-matrix.md`](verification-matrix.md).

## Configuration: compose zudo-doc, then drop every plugin

`app/zfb.config.ts` spreads `zudoDoc({...settings})` to adopt the package's
schema, collections, Markdown policy and defaults, then sets `plugins: []`
last. Every zudo-doc plugin runs in zfb's Node plugin host, so a non-empty
list would start Node at runtime. `packageOwnedRoutes: false` alone is not
enough: the preset still contributes doc-sources, search-index, theme-packs
and img-src-check plugins. `app/test/zudo-doc-preset.test.ts` names exactly
what the override discards, so a preset change fails a test and gets reviewed
instead of silently losing a feature.

The four shapes evaluated when this was decided:

| Candidate | Plugins | Node during build | Decision |
| --- | --- | --- | --- |
| wholesale `zudoDoc()` | routes + the four above | plugin host spawned | reject |
| `packageOwnedRoutes: false` | the four above | plugin host spawned | reject |
| `zudoDoc()` spread, then `plugins: []` | none | none | accept |
| hand-written zfb config | none | none | viable, rejected: duplicates package policy |

The preset warning that content exists while package routes are off is
expected.

## Routes are host-owned adapters

Every `@takazudo/zudo-doc/routes/*` entry imports virtual modules created by
the routes plugin, so those entries cannot be used under `plugins: []`. The
files under `app/pages/` are thin adapters over the public factories
(`route-context`, `chrome`, `doc-page-props`, `route-enumerators`,
`mdx-components`, `site-schema` and the navigation islands). Package route
sources may be read as reference but must not be copied wholesale; the
`plugins/*` entries are never imported.

## Native binary, not the npm wrapper

The host resolves `node_modules/@takazudo/zfb-<platform>/zfb` directly.
`node_modules/.bin/zfb` is a Node-shebang wrapper and would require Node at
runtime. All five platform carriers stay declared as optional dependencies so
the resolver's package map is stable, but lifecycle support is claimed only for
macOS arm64.

`scripts/lib/package-facts.json` records the admitted npm integrity and binary
size/SHA-256 of each carrier. The staging, macOS package and release scripts
verify the bundled darwin-arm64 binary against it, and CI re-derives the file
from npm (`pnpm run check:package-facts`). Refresh it with
`node scripts/package-facts.mjs --refresh` only as part of an audited bump.

## Hoisted, staged workspace

`app/` uses `nodeLinker: hoisted`. The bundled workspace is copied with
symlinks dereferenced, and pnpm's isolated `.pnpm` layout does not survive
that copy: transitive dependencies such as `hono` become unresolvable and every
content page 404s.

The build stages a pruned, lockfile-faithful copy under
`src-tauri/runtime-workspace/app/`. It admits an explicit allowlist, omits
development tools, non-host carriers and Node-only edges, and audits staged
text for fixture sentinels and checkout paths. Its refresh token comes from a
tree digest that also covers the staging code, so the writable app-data copy is
replaced only when the shipped bytes change.

## Peers that look unused

`katex` is reachable even with math off because `createMdxComponents()`
imports the package `MathBlock`. Optional peers for features CCResDoc keeps
off (`diff`, `@takazudo/zdtp`, `@takazudo/zudo-doc-history-server`) are not
installed; zudo-doc guards their loaders itself.
