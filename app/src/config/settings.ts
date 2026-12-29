// Serializable product settings for the plugin-free host route context.
// zudo-doc owns the behavior; CCResDoc owns only these product choices.

import { DEFAULT_SETTINGS } from "@takazudo/zudo-doc/config";
import themePackCatalog from "@takazudo/zudo-doc/catalog";
import runtimeThemePackSlugs from "./theme-pack-slugs.json";
import type {
  HeaderRightItem,
  Settings,
} from "@takazudo/zudo-doc/settings";

const catalogThemePackSlugs = themePackCatalog.packs.map(({ slug }) => slug);
if (JSON.stringify(catalogThemePackSlugs) !== JSON.stringify(runtimeThemePackSlugs)) {
  throw new Error("CCResDoc runtime theme-pack catalog is out of sync");
}
export const themePackSlugs = [...runtimeThemePackSlugs];

export const settings = {
  ...DEFAULT_SETTINGS,
  siteName: "CCResDoc",
  siteDescription: "Browse local Claude and Codex resources.",
  base: "/",
  trailingSlash: true,
  docsDir: "src/content/docs",
  // The package's Node generator stays off: the native host publishes source
  // snapshots. Keep the source configuration out of this serializable payload.
  docSources: [],
  // Every generated top-level category belongs in the site tree.
  siteTreeNavIgnore: [],
  defaultLocale: "en" as const,
  // No i18n: empty locales object (no locale-aware routes)
  locales: {} as Record<string, never>,
  // No versions
  versions: false as false,
  // No tags
  docTags: false,
  noindex: true,
  editUrl: false as string | false,
  githubUrl: "https://github.com/Takazudo/ccresdoc",
  // zudo-doc emits og:image only as an absolute URL, which requires siteUrl.
  // 4892 is the authored default loopback port for this documentation surface.
  siteUrl: "http://localhost:4892",
  // Only the SVG favicon is committed; omit ico/png slots so zudo-doc does
  // not emit the default four-file links for files this app does not ship.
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
  cjkFriendly: true,
  // Default dark, with light/dark toggle
  colorScheme: "Default Dark",
  colorMode: {
    defaultMode: "dark",
    lightScheme: "Default Light",
    darkScheme: "Default Dark",
    respectPrefersColorScheme: true,
  },
  // Sidebar resizer — drag the desktop sidebar's right edge to resize it
  // (width persisted in localStorage; client-side only, node-free).
  sidebarResizer: true,
  // Sidebar toggle for mobile
  sidebarToggle: true,
  tocToggle: true,
  dynamicPageTransition: true,
  // Simple footer (no link columns, just copyright)
  footer: {
    links: [] as Array<{ title: string; items: Array<{ label: string; href: string }> }>,
    copyright: `Copyright © ${new Date().getFullYear()} CCResDoc`,
  },
  // Source categories are runtime-owned and variable; the package's site tree
  // derives their navigation from generated content.
  headerNav: [],
  headerRightItems: [
    { type: "component", component: "search" },
    { type: "component", component: "ccresdoc-settings" },
    { type: "component", component: "theme-toggle" },
    { type: "component", component: "github-link" },
  ] as HeaderRightItem[],
  // No default-locale-only paths (no i18n)
  defaultLocaleOnlyPrefixes: [] as string[],
  imageEnlarge: true,
  // No HTML preview
  htmlPreview: undefined,
  // No frontmatter preview
  frontmatterPreview: false as false,
  packageOwnedRoutes: false,
  // Explicitly disabled optional features: the panel and history would add a
  // Node plugin or a peer package the node-free runtime does not ship. Math
  // stays off as a product choice; katex is still installed because the
  // package MDX components reach its loader statically.
  designTokenPanel: false,
  docHistory: false,
  math: false,
  themePack: "graphite",
  themePackSwitcher: true,
  themePacks: themePackSlugs,
} satisfies Settings;
