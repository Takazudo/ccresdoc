import type { Component } from "@takazudo/zfb/zudo-react";
import type { Child } from "@takazudo/zfb/zudo-react";
import { renderToString } from "@takazudo/zfb/zudo-react/server";
import { withIslandTestContext } from "@takazudo/zfb/zudo-react/testing";
import { beforeAll, describe, expect, it } from "vitest";
import {
  createContentRuntime,
  createMemoryProvider,
  type ContentProps,
  type ContentView,
  type MemoryEntry,
} from "@takazudo/zfb/content";
import themePackCatalog from "@takazudo/zudo-doc/catalog";
import NotFoundPage from "../pages/404";
import HomePage, { getStaticProps as getHomeStaticProps } from "../pages/index";
import DocsPage, {
  getStaticProps,
  paths,
  type DocsPageProps,
  type DocsRouteItem,
} from "../pages/docs/[[...slug]]";
import { loadPage } from "../pages/lib/_chrome";

type Components = Record<string, Component<Record<string, unknown>>>;
type Heading = { depth: number; text: string; slug: string };

function executable(
  component: (props: { components?: Components }) => unknown,
  headings: Heading[] = [],
): MemoryEntry["prepared"] {
  return {
    kind: "executable",
    component: component as (props: ContentProps) => unknown,
    headings,
  };
}

function doc(
  id: string,
  data: Record<string, unknown>,
  body: string,
  component: (props: { components?: Components }) => unknown,
  headings: Heading[] = [],
): MemoryEntry {
  return {
    id,
    data,
    format: "mdx",
    path: `${id}.mdx`,
    body,
    raw: body,
    prepared: executable(component, headings),
  };
}

const entries: MemoryEntry[] = [
  doc("index", { title: "Docs home", sidebar_position: 1 }, "# Docs home", () => (
    <p>Docs root content</p>
  )),
  doc(
    "claude/index",
    {
      title: "Claude Resources",
      sidebar_position: 10,
      description: "Browse selected Claude resources.",
    },
    '<CategoryNav categories={["claude-md", "claude-absent"]} />',
    ({ components }) => {
      const CategoryNav = components?.CategoryNav;
      return (
        <article data-resource-landing="claude">
          <h1>Claude Resources</h1>
          {CategoryNav ? (
            <CategoryNav categories={["claude-md", "claude-absent"]} />
          ) : null}
        </article>
      );
    },
  ),
  doc(
    "codex/index",
    {
      title: "Codex Resources",
      sidebar_position: 20,
      description: "Browse selected Codex resources.",
    },
    '<CategoryNav categories={["codex-agents-md", "codex-absent"]} />',
    ({ components }) => {
      const CategoryNav = components?.CategoryNav;
      return (
        <article data-resource-landing="codex">
          <h1>Codex Resources</h1>
          {CategoryNav ? (
            <CategoryNav categories={["codex-agents-md", "codex-absent"]} />
          ) : null}
        </article>
      );
    },
  ),
  doc(
    "claude-md/index",
    {
      title: "CLAUDE.md",
      description: "Generated instruction files",
      sidebar_position: 11,
      category_no_page: true,
      generated: true,
    },
    "",
    () => null,
  ),
  doc(
    "codex-agents-md/index",
    {
      title: "AGENTS.md",
      sidebar_position: 21,
      category_no_page: true,
      generated: true,
    },
    "",
    () => null,
  ),
  doc(
    "claude-md/project-nested",
    {
      title: "Nested generated resource",
      description: "A generated project instruction file",
      sidebar_position: 12,
      generated: true,
    },
    [
      "## Duplicate heading",
      "### Nested heading",
      "## Duplicate heading",
      "### Nested heading",
    ].join("\n\n"),
    ({ components }) => {
      const CategoryNav = components?.CategoryNav;
      return (
        <article data-generated-resource>
          <h2 id="duplicate-heading">Duplicate heading</h2>
          <h3 id="duplicate-heading-nested-heading">Nested heading</h3>
          <h2 id="duplicate-heading-1">Duplicate heading</h2>
          <h3 id="duplicate-heading-1-nested-heading">Nested heading</h3>
          {CategoryNav ? <CategoryNav categories={["claude-md"]} /> : null}
        </article>
      );
    },
    [
      { depth: 2, text: "Duplicate heading", slug: "duplicate-heading" },
      { depth: 3, text: "Nested heading", slug: "duplicate-heading-nested-heading" },
      { depth: 2, text: "Duplicate heading", slug: "duplicate-heading-1" },
      { depth: 3, text: "Nested heading", slug: "duplicate-heading-1-nested-heading" },
    ],
  ),
  doc(
    "codex-agents-md/project-nested",
    {
      title: "Nested Codex instruction",
      description: "A generated Codex instruction file",
      sidebar_position: 22,
      generated: true,
    },
    "Codex instruction content",
    () => <article data-generated-codex-resource>Codex detail</article>,
  ),
  doc(
    "private-draft",
    { title: "Draft", draft: true, sidebar_position: 90 },
    "draft",
    () => <p>draft</p>,
  ),
  doc(
    "guides/visible-child",
    { title: "Visible guide", sidebar_position: 50 },
    "visible guide",
    () => <p>Visible guide route content</p>,
  ),
  doc(
    "deep/unlisted-resource",
    { title: "Unlisted", unlisted: true, sidebar_position: 91 },
    "unlisted",
    () => <p>Unlisted route content</p>,
  ),
];

const provider = createMemoryProvider({ collections: { docs: entries } });
const runtime = createContentRuntime({ providers: [provider] });
const content: ContentView = await runtime.view();

// Every island a host-owned page ships. zfb's scanner supplies these names in
// a real build; an unexpected island fails rendering here.
const PAGE_ISLANDS = [
  "AppearanceBridge",
  "CCResDocBrowserToolbar",
  "DesktopSidebarToggle",
  "DesktopTocToggle",
  "FindInPageInit",
  "MobileToc",
  "SectionCueTooltip",
  "SettingsHeaderButton",
  "SidebarToggle",
  "SidebarTree",
  "ThemePackSwitcher",
  "ThemeToggle",
  "Toc",
];
const islandNames = PAGE_ISLANDS.map((name) =>
  Object.defineProperty(() => null, "name", { value: name }) as Component<Record<string, unknown>>,
);
const render = (node: Child) =>
  withIslandTestContext({ components: islandNames }, () => renderToString(node));

const request = new Request("http://127.0.0.1/");

async function pageProps(item: DocsRouteItem): Promise<DocsPageProps> {
  const { props } = await getStaticProps({
    content,
    props: item.props as unknown as Record<string, unknown>,
    params: { slug: item.params.slug.join("/") },
    request,
  });
  return { ...item.props, ...props, params: item.params } as DocsPageProps;
}

async function renderDoc(item: DocsRouteItem): Promise<string> {
  return render(await DocsPage(await pageProps(item), { content }));
}

async function renderHome(): Promise<string> {
  const { props } = await getHomeStaticProps({ content });
  return render(await HomePage(props, { content }));
}

async function renderNotFound(): Promise<string> {
  return render(await NotFoundPage({}, { content }));
}

describe("host-owned package route adapters", () => {
  let routeItems: DocsRouteItem[] = [];
  let routeParams: string[] = [];
  const routeItem = (slug: string) => {
    const item = routeItems.find((candidate) => candidate.params.slug.join("/") === slug);
    expect(item, slug).toBeDefined();
    return item!;
  };

  beforeAll(async () => {
    routeItems = await paths({ content });
    routeParams = routeItems.map((item) => item.params.slug.join("/"));
  });

  it("enumerates routes from metadata only, without preparing any document", async () => {
    const before = provider.prepareCount;
    const items = await paths({ content });
    expect(provider.prepareCount).toBe(before);
    expect(items.length).toBeGreaterThan(0);
    for (const item of items) {
      const props = item.props as unknown as Record<string, unknown>;
      expect(props).not.toHaveProperty("prepared");
      expect(props).not.toHaveProperty("headings");
      if (item.props.kind === "entry") {
        const entry = item.props.entry as unknown as Record<string, unknown>;
        expect(entry).toHaveProperty("ref");
        expect(entry).not.toHaveProperty("body");
        expect(entry).not.toHaveProperty("Content");
      }
    }
  });

  it("prepares only the requested entry in getStaticProps", async () => {
    const before = provider.prepareCount;
    const props = await pageProps(routeItem("claude-md/project-nested"));
    expect(provider.prepareCount).toBe(before + 1);
    expect(props.kind).toBe("entry");
    if (props.kind !== "entry") return;
    expect(props.prepared.meta.id).toBe("claude-md/project-nested");
    expect(props.headings.map((heading) => heading.slug)).toEqual([
      "duplicate-heading",
      "duplicate-heading-nested-heading",
      "duplicate-heading-1",
      "duplicate-heading-1-nested-heading",
    ]);

    const autoIndex = await getStaticProps({
      content,
      props: routeItem("guides").props as unknown as Record<string, unknown>,
      params: { slug: "guides" },
      request,
    });
    expect(autoIndex).toEqual({ props: {} });
    expect(provider.prepareCount).toBe(before + 1);
  });

  it("enumerates entry, auto-index, and unlisted routes with package rules", async () => {
    expect(routeParams).toContain("");
    expect(routeParams).toContain("claude-md/project-nested");
    expect(routeParams).toContain("deep/unlisted-resource");
    expect(routeParams).toContain("guides/visible-child");
    expect(routeParams).toContain("guides");
    // Unlisted entries keep a real route but do not manufacture a visible
    // category auto-index from an otherwise hidden branch.
    expect(routeParams).not.toContain("deep");
    expect(routeParams).toContain("claude");
    expect(routeParams).toContain("codex");
    expect(routeParams).not.toContain("claude-md");
    expect(routeParams).not.toContain("codex-agents-md");
    expect(routeParams).not.toContain("private-draft");

    const { routeCtx } = await loadPage(content);
    expect(routeCtx.enumerateDocsRoutes("en")).toEqual(
      expect.arrayContaining([
        "/docs/",
        "/docs/claude/",
        "/docs/codex/",
        "/docs/claude-md/project-nested/",
        "/docs/codex-agents-md/project-nested/",
        "/docs/deep/unlisted-resource/",
        "/docs/guides/visible-child/",
        "/docs/guides/",
      ]),
    );
  });

  it("renders generated MDX through package components without fallback output", async () => {
    const item = routeItem("claude-md/project-nested");

    const html = await renderDoc(item);

    expect(html).toContain("data-generated-resource");
    expect(html).toContain('id="duplicate-heading"');
    expect(html).toContain('id="duplicate-heading-1"');
    expect(html).toContain("Generated instruction files");
    expect(html).toContain("data-zfb-island");
    expect(html).not.toContain("data-zfb-content-fallback");
    expect(html).not.toContain("[zfb fallback render]");
  });

  it("renders both generic resource landings and omits absent category cards", async () => {
    for (const slug of ["claude", "codex"]) {
      const item = routeItem(slug);
      const html = await renderDoc(item);

      expect(html).toContain(`data-resource-landing="${slug}"`);
      expect(html).not.toContain("claude-absent");
      expect(html).not.toContain("codex-absent");
      expect(html).not.toContain("data-zfb-content-fallback");
    }
  });

  it("renders / as the exact canonical docs shell with no marketing cover", async () => {
    const home = await renderHome();
    const docsRoot = routeItem("");
    const canonical = await renderDoc(docsRoot);

    expect(home).toBe(canonical);
    expect(home).toContain("Docs root content");
    expect(home).not.toContain("data-home-page");
  });

  it("includes one initially hidden navigation overlay on every host-owned page", async () => {
    const pages = [
      await renderHome(),
      await renderNotFound(),
      ...(await Promise.all(routeItems.map((item) => renderDoc(item)))),
    ];
    for (const html of pages) {
      const shell = document.createElement("div");
      shell.innerHTML = html;
      const overlays = shell.querySelectorAll("#page-loading-overlay");
      expect(overlays).toHaveLength(1);
      expect(overlays[0].getAttribute("aria-hidden")).toBe("true");
      expect(overlays[0].hasAttribute("data-visible")).toBe(false);
      expect(overlays[0].querySelectorAll(".page-loading-spinner")).toHaveLength(1);
    }
  });

  it("renders the package chrome without fixed source tabs", async () => {
    const { routeCtx } = await loadPage(content);
    expect(routeCtx.settings.headerNav).toEqual([]);

    const docsRoot = routeItem("");
    const html = await renderDoc(docsRoot);

    expect(html).toMatch(/<a href="\/docs\/"[^>]*data-header-logo="true"/);
    expect(html).toContain('href="https://github.com/Takazudo/ccresdoc"');
    expect(html).not.toContain('categoryMatch="claude"');
    expect(html).not.toContain('categoryMatch="codex"');

    const shell = document.createElement("div");
    shell.innerHTML = html;
    const settingsIsland = shell.querySelector<HTMLElement>(
      '[data-zfb-island="SettingsHeaderButton"]',
    );
    expect(settingsIsland).not.toBeNull();
    expect(settingsIsland?.getAttribute("data-when")).toBe("load");
    expect(settingsIsland?.querySelector('button[aria-label="Open Settings"]')).not.toBeNull();
    // JS-only controls render pending until their own island activates.
    for (const name of ["ThemeToggle", "ThemePackSwitcher", "SettingsHeaderButton"]) {
      const button = shell.querySelector(`[data-zfb-island="${name}"] button`);
      expect(button, name).not.toBeNull();
      expect(button!.hasAttribute("data-zd-pending"), name).toBe(true);
    }
    expect(html).not.toContain("data-ccresdoc-load-controls-ready");
    const toolbarIsland = shell.querySelector<HTMLElement>(
      '[data-zfb-island="CCResDocBrowserToolbar"]',
    );
    expect(toolbarIsland).not.toBeNull();
    expect(toolbarIsland?.hasAttribute("data-ccresdoc-browser-toolbar-shell")).toBe(false);
    expect(
      toolbarIsland?.querySelector(':scope > nav[data-ccresdoc-browser-toolbar-shell]'),
    ).not.toBeNull();
    expect(toolbarIsland?.getAttribute("data-zfb-transition-persist")).toBe(
      "ccresdoc-browser-toolbar",
    );
    const siteSearch = shell.querySelector<HTMLElement>("site-search");
    expect(siteSearch).not.toBeNull();
    expect(siteSearch?.getAttribute("data-base")).toBe("/docs/");
    expect(siteSearch?.hasAttribute("data-disable-built-in-shortcut")).toBe(true);
    const mobileToggle = shell.querySelector<HTMLElement>(
      '[data-zfb-island="SidebarToggle"]',
    );
    expect(mobileToggle).not.toBeNull();
    const mobileProps = JSON.parse(
      mobileToggle!.getAttribute("data-props") ?? "null",
    );
    // With no headerNav, the drawer shows the same page tree as the desktop
    // sidebar (zudo-doc 19.2.0); it used to fall back to an empty main menu.
    const desktopTree = shell.querySelector<HTMLElement>('[data-zfb-island="SidebarTree"]');
    expect(desktopTree).not.toBeNull();
    const desktopProps = JSON.parse(desktopTree!.getAttribute("data-props") ?? "null");
    expect(mobileProps.nodes.length).toBeGreaterThan(0);
    expect(mobileProps.nodes).toEqual(desktopProps.nodes);
    expect(mobileProps.nodes.map((node: { href?: string }) => node.href)).toContain("/docs/claude/");
    expect(mobileProps.rootMenuItems).toEqual([]);
    expect(mobileProps.backToMenuLabel).toBeDefined();
  });

  it("wraps the toolbar row and package header in one non-persisted chrome region", async () => {
    const docsRoot = routeItem("");
    const shell = document.createElement("div");
    shell.innerHTML = await renderDoc(docsRoot);

    const region = shell.querySelector<HTMLElement>("[data-ccresdoc-chrome-region]");
    expect(region).not.toBeNull();
    // A persist key here would nest both children under a persisted ancestor,
    // and zfb lifts persist roots as a flat list — the nested pair would be
    // dropped on swap.
    expect(region!.hasAttribute("data-zfb-transition-persist")).toBe(false);
    expect(region!.closest("[data-zfb-transition-persist]")).toBeNull();

    const children = Array.from(region!.children);
    expect(children).toHaveLength(2);
    expect(children[0].getAttribute("data-zfb-island")).toBe("CCResDocBrowserToolbar");
    expect(children[0].querySelector("nav[data-ccresdoc-browser-toolbar-shell]")).not.toBeNull();
    expect(children[0].getAttribute("data-zfb-transition-persist")).toBe(
      "ccresdoc-browser-toolbar",
    );
    expect(children[1].tagName).toBe("HEADER");
    expect(children[1].hasAttribute("data-header")).toBe(true);
    expect(children[1].getAttribute("data-zfb-transition-persist")).toBe("header-en");
  });

  it("keeps both chrome persist roots through a real client-router body swap", async () => {
    const { swapFunctions } = await import("@takazudo/zfb-runtime/client-router");
    const parseDocument = async (slug: string) => {
      const item = routeItem(slug);
      return new DOMParser().parseFromString(
        // Only the body participates in this swap. happy-dom cannot load pack CSS.
        (await renderDoc(item)).replace(/<head>.*?<\/head>/s, ""),
        "text/html",
      );
    };

    const liveBody = document.importNode((await parseDocument("")).body, true);
    document.body.replaceWith(liveBody);
    const liveToolbar = document.querySelector(
      '[data-zfb-transition-persist="ccresdoc-browser-toolbar"]',
    );
    const liveHeader = document.querySelector(
      '[data-zfb-transition-persist="header-en"]',
    );
    expect(liveToolbar).not.toBeNull();
    expect(liveHeader).not.toBeNull();

    const incomingBody = document.importNode((await parseDocument("claude")).body, true);
    swapFunctions.swapBodyElement(incomingBody, document.body);

    // Node identity survives, and both roots land inside the freshly swapped-in
    // (non-persisted) region wrapper rather than the discarded old one.
    expect(liveToolbar!.isConnected).toBe(true);
    expect(liveHeader!.isConnected).toBe(true);
    const region = incomingBody.querySelector("[data-ccresdoc-chrome-region]");
    expect(region).not.toBeNull();
    expect(liveToolbar!.parentElement).toBe(region);
    expect(liveHeader!.parentElement).toBe(region);
  });

  it("keeps the generic sidebar available on source landings", async () => {
    const claude = routeItem("claude");
    const claudeHtml = await renderDoc(claude);
    expect(claudeHtml).toContain('href="/docs/claude/"');

    const shell = document.createElement("div");
    shell.innerHTML = claudeHtml;
    const mobileToggle = shell.querySelector<HTMLElement>(
      '[data-zfb-island="SidebarToggle"]',
    );
    expect(mobileToggle).not.toBeNull();
    const mobileProps = JSON.parse(
      mobileToggle!.getAttribute("data-props") ?? "null",
    );
    expect(Array.isArray(mobileProps.nodes)).toBe(true);
  });

  it("SSR-bootstraps every catalog theme pack and serializes switcher order", async () => {
    const docsRoot = routeItem("");
    const html = await renderDoc(docsRoot);
    const shell = document.createElement("div");
    shell.innerHTML = html;

    expect(html).toContain('data-theme-pack="graphite"');
    expect(html).toContain('var defaultMode="dark",respectPrefersColorScheme=true;');
    expect(html).toContain('var STORAGE_KEY="zudo-doc-theme";');
    expect(html).toContain("zudo-doc-theme-pack");
    expect(html).toContain("data-zd-theme-pack-loading");
    expect(html).toContain("theme-packs/\"+slug+\"/pack.css?v=");
    expect(html.indexOf('var STORAGE_KEY="zudo-doc-theme";')).toBeLessThan(
      html.indexOf('var KEY="zudo-doc-theme-pack";'),
    );

    const switcher = shell.querySelector<HTMLElement>(
      '[data-zfb-island="ThemePackSwitcher"]',
    );
    expect(switcher).not.toBeNull();
    const props = JSON.parse(switcher!.getAttribute("data-props") ?? "null");
    expect(props).toEqual({
      active: "graphite",
      base: "/",
      pendingUntilHydrated: true,
      order: themePackCatalog.packs.map(
        ({ slug, meta: { name, mode, description } }) => ({
          slug,
          name,
          mode,
          description,
        }),
      ),
    });
  });

  it("renders package 404 chrome with client-navigation wiring", async () => {
    const notFound = await renderNotFound();

    expect(notFound).toContain("Page not found.");
    expect(notFound).toContain('name="robots" content="noindex, nofollow"');
    expect(notFound).toContain('name="zfb-view-transitions-enabled" content="true"');
    expect(notFound).toContain("zfb:after-swap");
    expect(notFound).not.toContain("[zfb fallback render]");
  });
});
