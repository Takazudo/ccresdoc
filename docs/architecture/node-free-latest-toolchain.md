# Node-free latest-toolchain compatibility decision

Status: the integrated application contract is pinned to zfb
9.2.0 / zudo-doc 17.0.2 in `scripts/lib/toolchain-contract.mjs`. This document preserves the historical issue #93
architecture decision and its reproducible evidence; the current acceptance
commands and explicit host-only gaps are in
[`verification-matrix.md`](verification-matrix.md).

## Current integrated contract

- The published `@takazudo/zfb`, `@takazudo/zfb-runtime`,
  `@takazudo/zfb-md-wasm`, the lockfile-resolved slugifier, and five native
  carrier packages use `9.2.0`. The zudo-doc pin is `17.0.2`. The app and the
  compatibility fixture each use a frozen lockfile and validate it, and the
  installed tree, against the hand-written contract rather than against values
  read back from their own manifests.
- The zudo-doc theme catalog uses schema version 2: each catalog entry carries
  its package metadata under `pack.meta`. Theme synchronization validates that
  metadata, and runtime parity checks use `pack.meta.version` and
  `pack.meta.fonts.loaded`; the current catalog supplies the asset inventory.
- The host resolves the native package-root carrier at
  `node_modules/@takazudo/zfb-<platform>/zfb`, never the Node-shebang
  `node_modules/.bin/zfb` wrapper. The selected zfb config ends with
  `plugins: []`, so CCResDoc keeps its route adapters host-owned and does not
  start the package Node plugin host.
- Readiness is semantic: the Tauri host accepts `GET /docs/` only when it is
  successful and contains the current shell. The manager and mounted sources
  must serve matching generation markers and their same-origin island entry
  bundles. `/` is the server-rendered alias. Settings schema v3 supplies the
  catalog, and the app-owned manager is available with no active sources.
- The build stages a pruned, lockfile-faithful workspace at
  `src-tauri/runtime-workspace/app/`. Its refresh token is derived from a
  `sha256-tree-v1` digest covering staged bytes, generated theme assets, and the
  staging/digest implementation; the writable app-data copy is refreshed only
  when that token changes or its ready sentinel is absent.
- Runtime pruning excludes development tools, non-host carriers, disabled
  plugin/CLI dependencies, and audited Node-only edges including `esbuild` and
  `smol-toml`; the staged verifier asserts those exclusions before launch.
- `compatibility/node-free-latest/evidence/` is canonical: package facts,
  resolved configs, the four-way config matrix, and native-runtime observations
  are checked for drift before the complete frozen fixture check. The Linux
  staged probe proves HMR, zero plugin descriptors, zero Node-sentinel calls,
  process-group shutdown, and two serialized launches; it is not a macOS
  packaged WebView launch.

The runtime package is privacy-scoped. Staging copies an explicit app
allowlist, the committed favicon and social-card assets, and generated theme assets, omits `dist`, rejects generated
`claude-*`/`codex-*` detail/status and `.ccresdoc-*` transition namespaces, and
audits staged text for synthetic fixture sentinels and checkout paths. The
manifest records admitted files, package exclusions, digest/token, and audit
counts; the staged verifier, Linux two-launch probe, and macOS bundle script
recompute the same checks.

## Decision

Use zudo-doc's single-entry configuration to adopt its schema, collections, Markdown policy, and defaults, then override the plugin list after composition:

```ts
import { defineConfig } from "zfb/config";
import { zudoDoc } from "@takazudo/zudo-doc/config";

export default defineConfig({
  ...zudoDoc({
    siteName: "CCResDoc",
    siteDescription: "Browse Claude Code resources from your local ~/.claude/",
    port: 4892,
    base: "/",
    trailingSlash: true,
    docsDir: "src/content/docs",
    defaultLocale: "en",
    locales: {},
    versions: false,
    onBrokenMarkdownLinks: "warn",
    sidebarResizer: true,
    sidebarToggle: true,
    dynamicPageTransition: true,
    findInPage: true,
    claudeResources: false,
    codexResources: false,
    siteTreeNavIgnore: [],
    docHistory: false,
    llmsTxt: false,
    changelogs: false,
    packageOwnedRoutes: false,
    themePack: "default",
  }),
  plugins: [],
});
```

The final `plugins: []` is a security/runtime invariant, not a convenience. A regression assertion must inspect the composed object. `packageOwnedRoutes: false` alone is insufficient.

The preset warning that content exists while package routes are disabled is expected. CCResDoc must keep host-owned route files because every `@takazudo/zudo-doc/routes/*` entrypoint imports virtual modules created by `@takazudo/zudo-doc/plugins/routes`; enabling that plugin starts the Node plugin host. The host routes should use the public pure factories instead: `@takazudo/zudo-doc/route-context`, `chrome`, `home-page`, `doc-page-props`, `route-enumerators`, `mdx-components`, and the browser-safe `site-schema` helpers.

## Evidence and immutable inputs

The reproducible fixture is in `compatibility/node-free-latest/`. Its lockfile is independent of the current application migration. Run:

```sh
pnpm --dir compatibility/node-free-latest install --frozen-lockfile
pnpm --dir compatibility/node-free-latest run evidence:check
pnpm --dir compatibility/node-free-latest run assert:packages
pnpm --dir compatibility/node-free-latest run assert:configs
pnpm --dir compatibility/node-free-latest run probe:matrix
pnpm --dir compatibility/node-free-latest run check
pnpm --dir compatibility/node-free-latest run build
pnpm --dir compatibility/node-free-latest run probe:runtime
```

Committed evidence:

- `evidence/package-facts.json`: published package versions, npm integrity values, platform packages, and native binary facts.
- `evidence/resolved-configs.json`: resolved collections, Markdown configuration, and full plugin descriptors for all four candidates.
- `evidence/config-matrix.json`: native `zfb check` and build results plus Node-invocation evidence.
- `evidence/native-runtime.json`: port 4892 route serving, island marker, live content update (a `page` or `islands` reload event, recorded only as observed), the semantic process-group outcome (native leader, no Node plugin host or Node process; the group must be empty after teardown, zombies excluded), and the silent failing sentinel. PIDs, rows and event order are never recorded because they vary between runs.

`evidence:check` stays a byte-for-byte comparison. When it fails it first prints, per drifted file, the JSON paths that changed with bounded old and new values (`scripts/evidence-diff.mjs`), so an intermittent drift names its field. The runtime probe reads `/__zfb/reload` through the shared incremental SSE parser (`scripts/lib/sse-parser.mjs`), which dispatches only complete frames, including when a CRLF is split across network chunks. The native probe builds `native-runtime.json` through `scripts/native-runtime-evidence.mjs`, whose test (run by `check:compatibility`) proves that either `page`/`islands` order and any compiler-worker PIDs serialize to the committed file, while a group without the native leader, a Node process or plugin host, or a foreign reload event fails instead of drifting.

The app and fixture lockfiles record the exact published tarball resolutions
for the current pin. The immutable source anchors from issue #93 are retained
below as historical evidence rather than being treated as the current pin.

## Candidate results

| Candidate | Resolved plugins | Check | Build | Node during build | Decision |
| --- | --- | --- | --- | --- | --- |
| wholesale `zudoDoc()` | routes, search-index, theme-packs, img-src-check, zdtp-loader | pass | pass (fixture-clean copy) | plugin host invoked | reject |
| `packageOwnedRoutes:false` | search-index, theme-packs, img-src-check, zdtp-loader | pass | pass | plugin host invoked | reject |
| selected spread override | none | pass | pass | zero | accept |
| fully manual zfb config | none | pass | pass | zero | viable control, reject duplicated policy |

The wholesale rejection rests on plugin-host invocation: the build spawns
`plugin-host.mjs` under Node, which violates the Node-free contract. The probe
runs wholesale on a fixture-clean temp copy: it deletes `pages/docs/probe.tsx`
(which would collide with the injected `/docs/[[...slug]]` catch-all) and
replaces `probe.mdx` with plain content (it used the host page's
`ProbeCounter`), so no failure comes from the fixture. The repo fixture is never
modified. Against the full build output the matrix asserts a successful build
(`buildStatus` 0, `pages built`), no `route URL collision`, no missing
`ProbeCounter`, and no `bundler step failed` / `Could not resolve "diff"`.
The earlier `diff` bundler failure (through zudo-doc 5.19.0) is no longer
demonstrated. In zudo-doc 10.0.2 the optional peer is reached only through
`dist/diff-loader.js`, a guarded `await import("diff")` that falls back to
`null`, and the build succeeds without `diff` installed.

The selected native Linux probe served `/` and `/docs/probe/`, emitted the `ProbeCounter` hydration marker and props, rebuilt after a watched MDX edit, sampled only the native zfb process, and recorded no call to the failing `node` sentinel. The integrated staged-runtime probe repeats this contract against the pruned application workspace. Real-WebView visual parity remains a documented macOS release gate.

## Current dependency contract

`scripts/lib/toolchain-contract.mjs` is the audited source of truth; the
summary below must agree with it.

- `@takazudo/zfb`, `@takazudo/zfb-runtime`, and `@takazudo/zfb-md-wasm` use `9.2.0`.
- `@takazudo/zudo-doc` uses `17.0.2`. The exact-version `minimumReleaseAgeExclude` entries cover the audited zfb family and zudo-doc.
- Direct optional platform packages at `9.2.0`: `zfb-darwin-arm64`, `zfb-darwin-x64`, `zfb-linux-arm64-gnu`, `zfb-linux-x64-gnu`, `zfb-win32-x64-msvc`. pnpm installs only the matching host package, but explicit declarations keep the Tauri resolver and cross-platform package map stable.
- Reachable peers: `zod@4.6.7` and `katex@0.19.1`. KaTeX is reachable even with `math:false` because `createMdxComponents()` imports the package `MathBlock` implementation.
- App devDependencies: `typescript@5.9.2`, `vitest@4.1.12`, `happy-dom@21.0.4`, `vite@8.3.7` (test resolution only, never a production dependency) and `playwright@1.62.1`. The probe declares only `typescript`.

The contract forbids direct declarations of Preact, `preact-render-to-string`,
`@types/react`, Tailwind and its Vite plugin, the Cloudflare adapter, `clsx`,
`gray-matter`, `mermaid`, `remark-cjk-friendly` and `remark-directive`
(`FORBIDDEN_DIRECT_DEPENDENCIES`). zudo-react is zfb's own JSX runtime and
zudo-wind its own utility compiler. Do not add optional peers `diff`,
`@takazudo/zdtp`, or `@takazudo/zudo-doc-history-server`; those belong to
features CCResDoc keeps off.

Use Node `>=26.15.0` (CI runs 26.15.0), pnpm `>=12.0.0`,
`packageManager: pnpm@12.26.0`, `nodeLinker: hoisted` (in `pnpm-workspace.yaml`
only), a frozen install and a 1440-minute `minimumReleaseAge`. The Node floor follows
`@takazudo/zudo-doc` 17's `engines`; the pnpm pins match zudo-front-builder's. pnpm 12 writes each lockfile as two YAML
documents: the first pins pnpm itself, and the validators audit both. Its
`allowBuilds` map refuses esbuild's install script, which never ran under
pnpm 10 either. Hoisting remains required by the current Tauri
copy/dereference staging design: the bundled workspace is copied with symlinks
dereferenced, so pnpm's isolated `.pnpm` layout is not a valid runtime shape.

## Entrypoint contract

No zfb or zudo-doc package is patched. The browser gate exercises skipped view
transitions and genuine DOM update rejection. The retired zudo-doc patch and
the upstream surface that replaced it are described in
[`zudo-doc-find-search-patch.md`](zudo-doc-find-search-patch.md).

Usable with `plugins: []`:

- configuration/defaults: `config`, `settings`, `docs-schema`, `directive-vocabulary-defaults`, `i18n-defaults`, `color-schemes-defaults`;
- host route composition: `route-context`, `chrome`, `home-page`, `doc-page-props`, `route-enumerators`, `doc-route-paths`, `mdx-components`, `category-nav`;
- navigation/islands: `site-schema`, `sidebar-tree`, `sidebar-tree-island`, `sidebar-toggle-island`, `desktop-sidebar-toggle-island`, `site-tree-nav-island`, `tree-nav-shared`, `smart-break`, `sidebar-active-slug`, `current-path`;
- styling/types: `theme.css`, `safelist.css`, `content.css`, `page-loading.css`, `features.css`, `tsconfig.base.json` (zudo-react JSX), `virtual-modules.d.ts`, and the official zfb config declarations.

zudo-doc 17 ships controlled Search commands and keeps the disabled ZDTP,
KaTeX and diff loaders behind package-owned disabled gates, so `plugins: []`
needs no consumer stub. CCResDoc carries its controlled Find implementation in
the app. See [the Find and Search contract](zudo-doc-find-search-patch.md).

Not usable under the invariant: `routes/*` (requires route-context virtual modules) and `plugins/*` (starts the Node host). Package route source files may be read as reference but must not be copied wholesale.

## File-by-file ownership matrix

This table is the issue #93 migration record. Its JSX row predates the move
to zudo-react, and `_chrome.ts` is now `_chrome.tsx`. Since zfb 8 / zudo-doc 15
the host routes no longer build a module-scope `createRouteContext`; they call
`createChromeLoader(payload, …)` per request content view.

| Current path/domain | Action | Replacement/constraint |
| --- | --- | --- |
| `app/zfb.config.ts` | replace | selected spread override above; assert final plugins are exactly `[]` |
| `app/zfb-shim.d.ts` | delete | official `zfb/config` declarations plus zudo-doc base/virtual declarations |
| `app/tsconfig.json` | replace | extend `@takazudo/zudo-doc/tsconfig.base.json`; Preact automatic JSX; keep `@/*`; no `@types/react` |
| `app/src/styles/global.css` | replace baseline, retain product overrides | import `theme.css`, `safelist.css`, `content.css`, `page-loading.css`, `features.css` in that order; retain only CCResDoc tokens, code presentation, focus/accessibility, and Tauri-specific overrides |
| `app/src/config/settings.ts` | keep as thin typed data | one host settings object shared by `zudoDoc()` and local `createRouteContext`; remove flat heading-ID option |
| `color-schemes.ts`, `color-scheme-utils.ts`, `i18n.ts`, `docs-schema.ts` | delete | package default exports; schema becomes package `.passthrough()` and gains current standard fields |
| `pages/index.tsx`, `pages/404.tsx`, `pages/docs/[[...slug]].tsx` | keep filenames, replace bodies | thin host-owned wrappers built from `createRouteContext`/`createChrome`; do not import `routes/*` |
| `pages/_data.ts` | delete | route-context `stableDocs`, nav-source, and route-enumerator APIs |
| `pages/_mdx-components.ts` | replace | thin `createMdxComponents()` binding; retain only the generated `CategoryNav categories={...}` bridge and genuinely host-only extras |
| `pages/lib/_*.ts(x)` | delete after consolidation | replace with at most `_route-context.ts` and `_chrome.ts` thin adapters using public factories |
| `src/types/docs-entry.ts`, `src/types/locale.ts` | delete | `site-schema`, `doc-page-props`, and settings-derived types |
| `src/utils/base.ts`, `docs.ts`, `slug.ts` | delete | route-context URL helpers, browser-safe `site-schema`, and `@takazudo/zudo-doc/slug` |
| `src/components/sidebar-tree.tsx`, `sidebar-toggle.tsx`, `tree-nav-shared.tsx`, `src/utils/smart-break.tsx` | delete after parity tests | package navigation/island/helper entrypoints listed above |
| `src/components/client-router-bootstrap.tsx` | delete | package chrome/body-end islands and `@takazudo/zfb-runtime/client-router` |
| `src/content/docs/**` | keep | Rust-generated/live content remains the source; representative committed fixture stays |
| `crates/ccresdoc-claude-md/**` | keep | in-process safe generator/watcher; only schema-contract deltas may change later |
| `src-tauri/src/main.rs` | keep | native package map/direct binary supervision; never use `.bin/zfb` |
| `src-tauri/tauri.conf.json` | keep | port 4892, writable resource copy, CSP/navigation contract; downstream packaging prunes by measured reachability |

Schema delta: use zudo-doc's standard passthrough schema. Existing `title`, `description`, `sidebar_position`, `sidebar_label`, `draft`, `unlisted`, `hide_sidebar`, `hide_toc`, `slug`, `generated`, and `category_no_page` remain valid. It additionally supports category/tag/pagination/wide/history/standalone/category ordering fields and preserves unknown host frontmatter. Heading IDs change from flat to mandatory hierarchical allocation; tests must cover duplicate headings and TOC anchors. The Rust generator does not need a format change for this gate.

## Native/Tauri facts and remaining verification

The current canonical fact for `@takazudo/zfb-darwin-arm64@9.2.0` is a
103,194,304-byte executable `zfb` at archive mode `0755`, with SHA-256
`fbebafc4549faeb2f8959b0dda790112e7dcae1b472e5bbffce1d41b59c2022b`
(`compatibility/node-free-latest/evidence/package-facts.json`). Its
runtime path is `app/node_modules/@takazudo/zfb-darwin-arm64/zfb`; the npm JS
wrapper is Node-based and forbidden at runtime. The Mach-O, package extraction,
staged-bundle, and real WebView launch assertions run in the separate
macOS-arm64 host gate; Linux must not claim that launch.

Historical issue #93 ran the native lifecycle on Linux x64. Its earlier package
facts and decision-gate outputs remain below as history; the integrated staged
probe and the separate macOS-arm64 host gate are the current evidence.

## Historical decision-gate records

The issue-numbered outputs below preserve the decisions and version facts that
led to the current architecture. They are historical records, not current
dependency instructions; use the current integrated contract and verification
matrix above for present-day work.

## Exact downstream `Decision gate output` replacements

### Issue #94

Decision gate output: Pin `@takazudo/zfb`, `@takazudo/zfb-runtime`, and `@takazudo/zfb-md-wasm` exactly to `2.7.1`, and `@takazudo/zudo-doc` exactly to `5.6.0`. Retain direct optional `@takazudo/zfb-{darwin-arm64,darwin-x64,linux-arm64-gnu,linux-x64-gnu,win32-x64-msvc}` pins at `2.7.1`; pnpm installs only the host match, but the manifest must preserve the Tauri package map. Direct reachable peers are `preact@10.29.1`, `preact-render-to-string@6.6.7`, `zod@4.3.6`, and `katex@0.16.22`; KaTeX is reachable through `createMdxComponents()`. Use `tailwindcss@4.2.0`, `@tailwindcss/vite@4.2.0`, and `typescript@5.9.2`; establish `vitest@4.0.17` + `happy-dom@20.7.0`. Remove `@takazudo/zfb-adapter-cloudflare`; remove direct `clsx`, `gray-matter`, `mermaid`, `remark-cjk-friendly`, `remark-directive`, and `@types/react` when their local consumers are removed. Do not add `diff`, `@takazudo/zdtp`, or `@takazudo/zudo-doc-history-server`. Require Node >=22, pnpm >=10, an exact packageManager, `nodeLinker: hoisted`, frozen install, and minimumReleaseAgeExclude entries for every first-party/platform pin. Commands: `pnpm install --frozen-lockfile`, pin/lock validator, `pnpm exec tsc --noEmit`, `pnpm exec zfb check`, Vitest, then native `zfb build`.

### Issue #95

Decision gate output: Implement `defineConfig({ ...zudoDoc({ siteName:"CCResDoc", siteDescription:"Browse Claude Code resources from your local ~/.claude/", port:4892, base:"/", trailingSlash:true, docsDir:"src/content/docs", defaultLocale:"en", locales:{}, versions:false, onBrokenMarkdownLinks:"warn", sidebarResizer:true, sidebarToggle:true, dynamicPageTransition:true, findInPage:true, claudeResources:false, docHistory:false, llmsTxt:false, changelogs:false, packageOwnedRoutes:false, themePack:"default" }), plugins:[] })`; assert the final resolved list is exactly empty. Use `@takazudo/zudo-doc/config`, `settings`, `docs-schema`, `directive-vocabulary-defaults`, `i18n-defaults`, and `color-schemes-defaults`. Retain zudo-doc defaults for hierarchical heading IDs, GFM task lists/footnotes/autolinks, directives, Mermaid, reading time, code enrichment/tabs, ruby, TOC export, image dimensions, link validation, class-mode highlighting, stripMdExt, and resolveMarkdownLinks. Delete `app/zfb-shim.d.ts`, extend `@takazudo/zudo-doc/tsconfig.base.json`, use Preact automatic JSX, and remove `@types/react`. In `global.css`, import `theme.css`, `safelist.css`, `content.css`, `page-loading.css`, then `features.css`; retain only CCResDoc tokens, code presentation, focus/accessibility, and Tauri overrides. Delete local color-scheme/default-i18n/docs-schema mirrors after consumers move. Test duplicate hierarchical anchors, directives, GFM, links, code classes, Mermaid markup, and zero plugins with `pnpm exec tsc --noEmit && pnpm exec zfb check && pnpm exec zfb build`.

### Issue #96

Decision gate output: Keep host-owned `pages/index.tsx`, `pages/404.tsx`, and `pages/docs/[[...slug]].tsx` because `plugins:[]` means `virtual:zudo-doc-*` modules do not exist; do not import `@takazudo/zudo-doc/routes/*`. Replace their bodies with thin adapters using `@takazudo/zudo-doc/route-context`, `chrome`, `home-page`, `doc-page-props`, `route-enumerators`, `doc-route-paths`, `mdx-components`, `category-nav`, and browser-safe `site-schema`. Consolidate `pages/lib/_*.ts(x)` to at most `_route-context.ts` and `_chrome.ts`; delete `_data.ts`, local route/data/chrome mirrors, `src/types/{docs-entry,locale}.ts`, and `src/utils/{base,docs,slug}.ts` only after parity. Replace `_mdx-components.ts` with `createMdxComponents()` plus the generated `<CategoryNav categories={...}>` bridge and genuine host extras. Virtual modules and package `routes/*` are unavailable by design. Required routes/states: `/`, `/404`, `/docs/`, `/docs/claude/`, a nested generated resource, a category_no_page root, draft/unlisted fixtures, and a missing URL; verify production and native dev rendering, duplicate-heading anchors, island markers/client navigation, and no fallback-render marker.

### Issue #97

Decision gate output: Target `@takazudo/zudo-doc/sidebar-tree-island`, `sidebar-toggle-island`, `desktop-sidebar-toggle-island`, `site-tree-nav-island`, `tree-nav-shared`, `smart-break`, `sidebar-active-slug`, `current-path`, `sidebar-utils`, and browser-safe `site-schema`; delete local `sidebar-tree.tsx`, `sidebar-toggle.tsx`, `tree-nav-shared.tsx`, and `smart-break.tsx` after parity. Retain only a thin adapter for CCResDoc's generated category grouping if package `nav-scope` cannot express it; do not retain duplicated tree keyboard/rendering logic. Automated DOM states: roving tabindex, Arrow/Home/End/Enter/Space, roles/labels, expanded/selected, focus restore, persisted open state, filter, active path after soft navigation, no duplicate handlers, mobile drawer/inert, theme toggle, smart path wrapping, and connector geometry. Run Vitest/happy-dom plus the issue's browser harness at desktop 1440x900 and narrow 390x844; manually inspect horizontal overflow and focus rings in both light/dark modes.

Issue #97 resolved this gate with direct package ownership and no generated-
category adapter. The historical zudo-doc 5.6.0 public sidebar used native links and
disclosure buttons rather than a WAI-ARIA tree, so roving tabindex and tree-level
Arrow/Home/End handling are not applicable to the selected upstream component.
The supported DOM states and this explicit deviation are guarded and documented
in `app/test/navigation-islands.test.tsx` and
`docs/architecture/sidebar-navigation.md`; a host keyboard/rendering fork was
not retained.

### Issue #98

Decision gate output: The final schema is `@takazudo/zudo-doc/docs-schema`'s passthrough schema. Existing generator fields remain valid: `title`, `description`, `sidebar_position`, `sidebar_label`, `draft`, `unlisted`, `hide_sidebar`, `hide_toc`, `slug`, `generated`, and `category_no_page`; current schema additionally accepts `category`, `tags`, `search_exclude`, pagination overrides, `wide`, `doc_history`, `standalone`, and `category_sort_order`, and preserves unknown fields. Routes remain `/docs/` plus hierarchical generated slugs; `category_no_page` emits navigation metadata without a page, draft stays unrouted, and unlisted stays routable but absent from navigation. Heading IDs are now hierarchical and require no generator frontmatter change. Keep the in-process Rust generator/watcher and `<CategoryNav categories={...}>`; update only the thin MDX binding if Task #96 requires it. Test unchanged-input idempotence, safe `~/.claude` scoping, category ordering/no-page behavior, generated markers, escaping, duplicate headings, changed-content HMR, and representative skills/commands/agents/CLAUDE.md fixtures.

### Issue #99

Decision gate output: Resolve macOS arm64 directly to `app/node_modules/@takazudo/zfb-darwin-arm64/zfb`, never `node_modules/.bin/zfb`. Package `2.7.1` contains a mode-0755 Mach-O arm64 binary, size 173246016, SHA-256 `35bfa2b2cf8ffc6b5ddefdf712155e02ad6aa5e947ffcf41ee57f8e48ff2d7a0`, npm integrity `sha512-fQUZIsEXxl35N12lKUBAd7QNZT5o7dKuZDHNkNe8IblP7zvw1uGqxJO7M4cQ2m+AITMCSmHK5lG2uI/vKgMPRA==`. Preserve the five-platform map, but claim lifecycle support only for tested macOS arm64. Stage a writable lockfile-faithful app workspace with the selected zero-plugin config, required package JS/CSS, Preact/runtime/Zod/KaTeX and matched native binary; exclude TypeScript, test/lint tools, Cloudflare adapter, non-host binaries, and disabled-plugin optional peers only after an actual pruned-copy reachability probe. Launch `zfb dev --port 4892`; prepend a recording/failing node sentinel, sample repeatedly through startup/route/HMR, assert zero plugin descriptors and zero sentinel calls, then verify readiness/retry/refresh-token/process-group shutdown. Reuse `pnpm --dir compatibility/node-free-latest run probe:runtime` as the Linux contract and add the macOS-arm64 Tauri/package counterpart.

### Issue #100

Decision gate output: Final matrix: frozen install and pin/lock/installed validation; `pnpm exec tsc --noEmit`; `pnpm exec zfb check`; Vitest/happy-dom frontend suites; production native `zfb build`; rendered `/`, `/404`, `/docs/`, `/docs/claude/`, nested generated resource, category_no_page, draft/unlisted, duplicate-heading/directive/GFM/Mermaid/code, and missing-route assertions; hydration/client-navigation/theme/sidebar keyboard/mobile/inert states; `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`; Rust generate/watch/live-smoke and unchanged-write checks; macOS-arm64 `cargo tauri build` plus packaged launch. Across startup, representative routes, and content HMR, use the recording/failing Node sentinel, repeated process samples, zero resolved plugins, and assert no `plugin-host.mjs`; inspect the pruned packaged workspace and direct `@takazudo/zfb-darwin-arm64/zfb` mode/path. Fixture commands are `pnpm --dir compatibility/node-free-latest install --frozen-lockfile`, `run assert:packages`, `run assert:configs`, `run probe:matrix`, `run check`, `run build`, and `run probe:runtime`. Visual checks: 1440x900 and 390x844, light/dark, focus rings, overflow, mobile drawer, theme toggle, hydrated counter/control interaction, and soft navigation. Close debt #54/#55/#56 only when final CSS evidence, type/check gates, and packaged dependency inspection respectively pass.
