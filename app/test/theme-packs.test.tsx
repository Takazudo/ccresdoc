import { describe, expect, it } from "vitest";
import themePackCatalog from "@takazudo/zudo-doc/catalog";
import { resolveThemePackSsrSlug } from "@takazudo/zudo-doc/theme";
import { settings, themePackSlugs } from "@/config/settings";
import { themePackRegistry } from "../pages/lib/_route-context";
import { config } from "../zfb.config";
import { DEFAULT_THEME_PACK as BRIDGE_DEFAULT_THEME_PACK } from "../src/appearance/bridge";
import { DEFAULT_THEME_PACK as SYNC_DEFAULT_THEME_PACK } from "../scripts/sync-theme-packs.mjs";

describe("CCResDoc theme-pack host integration", () => {
  it("derives settings and the typed route registry from the public catalog", () => {
    expect(themePackSlugs).toEqual(
      themePackCatalog.packs.map(({ slug }) => slug),
    );
    expect(settings.themePack).toBe("graphite");
    expect(settings.themePackSwitcher).toBe(true);
    expect(settings.themePacks).toEqual(themePackSlugs);
    expect(themePackRegistry).toEqual(themePackCatalog.packs);
    const stylesheetless = themePackRegistry.filter(
      ({ hasStylesheet }) => !hasStylesheet,
    );
    expect(stylesheetless.map(({ slug }) => slug)).toEqual(["classic"]);
    expect(themePackRegistry.some(({ slug }) => slug === "default")).toBe(false);
    expect(resolveThemePackSsrSlug(themePackRegistry, settings)).toBe(
      "graphite",
    );
  });

  it("keeps every copy of the default pack in step with the configured one", () => {
    // The client island and the sync script hold their own literal so neither
    // bundles the settings module or the zod-backed registry.
    expect(BRIDGE_DEFAULT_THEME_PACK).toBe(settings.themePack);
    expect(SYNC_DEFAULT_THEME_PACK).toBe(settings.themePack);
  });

  it("keeps the compatible preset settings and intentional host deviations", () => {
    expect(settings).toMatchObject({
      cjkFriendly: true,
      imageEnlarge: true,
      tocToggle: true,
      noindex: true,
      siteUrl: "http://localhost:4892",
      sidebarResizer: true,
      sidebarToggle: true,
      dynamicPageTransition: true,
      docSources: [],
      siteTreeNavIgnore: [],
      packageOwnedRoutes: false,
      designTokenPanel: false,
      docHistory: false,
      math: false,
      headerNav: [],
      favicon: {
        svg: "/favicon.svg",
      },
      metaTags: {
        description: false,
        keywords: false,
        ogImage: "/img/social-card.png",
        ogSiteName: true,
        twitterCard: "summary_large_image",
      },
    });
    expect(settings.headerRightItems).toEqual([
      { type: "component", component: "search" },
      { type: "component", component: "ccresdoc-settings" },
      { type: "component", component: "theme-toggle" },
      { type: "component", component: "github-link" },
    ]);
    expect(config.plugins).toEqual([]);
    expect(config.markdown?.cjkFriendly).toBe(true);
  });
});
