# Controlled Find and Search on unpatched zudo-doc

CCResDoc consumes `@takazudo/zudo-doc@17.0.2` unpatched, like the independent
compatibility fixture. The dependency contract rejects any reintroduced
`patchedDependencies` entry, and the installed-tree check requires the upstream
Search command API and the disabled ZDTP gate this app relies on.

## Find in Page

zudo-doc 11 retired its Tauri-only Find export, and current releases have no
`@takazudo/zudo-doc/find-in-page` subpath. CCResDoc retains the controlled
native Find behavior in `app/src/browser-chrome/find-in-page/`. This is the
published 10.0.2 implementation with CCResDoc's former consumer patch applied.
Its source tag and local changes are recorded in `ZUDO_DEPS_PINS.md`.
The app controls the `Cmd/Ctrl+F` binding through its browser command adapter,
while the Find island opts out of its built-in shortcut. It excludes hidden,
chrome and control text, removes marks on route change, and restores the
original document text on close.

## Search

zudo-doc 17.0.0 shipped what the former 15.0.3 consumer patch added:
SearchWidget's `disableBuiltInShortcut` prop, and
`@takazudo/zudo-doc/search-widget-script`'s `openSearch`, `closeSearch`,
`refreshSearch` and `SEARCH_COMMAND_EVENT` (`zudo-doc:search-command`, detail
`{ type, refresh }`). The upstream element also rejects superseded index
fetches, aborts in-flight work and removes its listeners and timers on
disconnect, and sets WebKit's `autocorrect="off"` on the input. The app opens
Search through `openSearch()` and opts out of the built-in `Cmd/Ctrl+K`
listener, which preserves user-rebound shortcuts and live search after native
source publication.

## Disabled optional peers

CCResDoc runs with `plugins: []` and declares no `@takazudo/zdtp`, `diff` or
`@takazudo/zudo-doc-history-server` peer. Since 17.0.0 the always-bundled graph
imports package-owned disabled gates (`zdtp-loader-gate`, `katex-loader-gate`,
`diff-loader-gate`), and only a feature's own loader plugin swaps in the real
loader. The former `zdtp-loader.js` shield is therefore unnecessary.

## Tests

CCResDoc's app tests exercise both the app-owned Find engine and the upstream
Search commands, including shortcut ownership and stale response rejection.
The runtime source allowlist includes the app-owned Find files so frozen
installs and packaged bundles carry the same behavior. Reintroduce a consumer
patch only with a matching contract entry, hash and documentation here.
