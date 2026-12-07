// One package-facing chrome seam for all host-owned pages. zudo-doc owns the
// markup and behavior. The host binding changes only product-level slots; the
// package derives desktop/mobile navigation and scoped sidebars from settings.
// `await loadPage(ctx.content)` returns the route context and chrome for the
// request's content view; there is no module-level content state.

import { Island } from "@takazudo/zfb";
import { createChromeLoader } from "@takazudo/zudo-doc/chrome";
import { createHeaderWithDefaults } from "@takazudo/zudo-doc/header-with-defaults";
import type { RouteContext } from "@takazudo/zudo-doc/route-context";
import { FindInPageInit } from "@/browser-chrome/find-in-page/index.js";
import { SearchWidget, type SearchWidgetProps } from "@takazudo/zudo-doc/search-widget";
import { PageLoadingOverlay } from "@takazudo/zudo-doc/page-loading";
import { payload, settings } from "./_route-context";
import { SettingsHeaderButton } from "./_settings-button";
import { AppearanceBridge } from "@/appearance/bridge";
import { CCResDocBrowserToolbar } from "@/browser-chrome/toolbar";
import { DocumentSourcesManager } from "@/document-sources/manager";

export { openSettingsFromDocs, SettingsHeaderButton } from "./_settings-button";

export const BROWSER_TOOLBAR_PERSIST_KEY = "ccresdoc-browser-toolbar";

// Stored in header component maps, so it keeps zfb's Fragment-wrapped
// fixed-target shape; a bare Island return would escape into an opaque map.
function SettingsHeaderButtonIsland() {
  return (
    <>
      <Island when="load">
        <SettingsHeaderButton />
      </Island>
    </>
  );
}

// The toolbar island persists across client navigation so its history
// listeners stay alive for page-load. The host-owned exclusion marker sits on
// the toolbar's own <nav>, not on the island transport.
function BrowserToolbarIsland() {
  return (
    <Island when="load" persist={BROWSER_TOOLBAR_PERSIST_KEY}>
      <CCResDocBrowserToolbar />
    </Island>
  );
}

// Only the app-owned checked-in article uses this MDX extra. Its server
// boundary contains no source paths or settings; the client island asks the
// scoped native bridge after activation in the trusted main WebView.
function DocumentSourcesManagerIsland() {
  return (
    <>
      <Island when="load">
        <DocumentSourcesManager />
      </Island>
    </>
  );
}

// Built once per route context (the loader caches chrome per context). The
// island components it references stay module-level static imports so zfb's
// island scanner still reaches them through route -> this module -> island.
function createChromeRegion(routeCtx: RouteContext) {
  function ControlledSearchWidget(props: Record<string, unknown>) {
    const searchProps = props as unknown as SearchWidgetProps;
    return (
      <SearchWidget
        {...searchProps}
        base={routeCtx.withBase("/docs/")}
        disableBuiltInShortcut={true}
      />
    );
  }

  const PackageHeaderBase = createHeaderWithDefaults({
    ...routeCtx,
    components: {},
    hostBindings: {
      headerRightComponents: { "ccresdoc-settings": SettingsHeaderButtonIsland },
      SearchWidget: ControlledSearchWidget,
    },
    withBase: (path: string) =>
      routeCtx.withBase(path === "/" ? "/docs/" : path),
  });

  // The browser toolbar row and the package header are one fixed chrome unit.
  // The host-owned wrapper carries the sticky positioning and the stacking
  // context; both children keep their own independent persist keys.
  //
  // The wrapper itself must NEVER carry a persist key. zfb lifts each persist
  // root independently, so a nested child root's swap target is discarded
  // together with the incoming ancestor subtree it lives in. A persisted
  // wrapper would also defeat the header's locale-keyed replacement.
  return function ChromeRegion(props: Parameters<typeof PackageHeaderBase>[0]) {
    return (
      <div data-ccresdoc-chrome-region="">
        <BrowserToolbarIsland />
        <PackageHeaderBase {...props} />
      </div>
    );
  };
}

function AppearanceBodyEnd() {
  return (
    <>
      {settings.dynamicPageTransition ? <PageLoadingOverlay /> : null}
      <Island when="load">
        <AppearanceBridge />
      </Island>
      <Island when="load">
        <FindInPageInit disableBuiltInShortcut={true} />
      </Island>
    </>
  );
}

/** Route context + chrome for a request's content view. */
export const loadPage = createChromeLoader(payload, {
  BodyEndIslands: AppearanceBodyEnd,
  headerRightComponents: { "ccresdoc-settings": SettingsHeaderButtonIsland },
  mdxExtras: { DocumentSourcesManager: DocumentSourcesManagerIsland },
  routeBindings: (routeCtx) => ({ Header: createChromeRegion(routeCtx) }),
});
