import { zudoDoc } from "@takazudo/zudo-doc/config";
import { describe, expect, it } from "vitest";
import { config } from "../zfb.config";
import { settings } from "../src/config/settings";

// zfb.config.ts replaces the preset's plugin list with `plugins: []` because
// every zudo-doc plugin runs in zfb's Node plugin host, which the app never
// starts. This list is what that override discards, so a preset that adds,
// renames or drops a plugin fails here and must be reviewed: the app may need
// a host-owned replacement (as it has for routes, doc sources and search).
const pluginNames = (value: { plugins?: Array<{ name: string }> }) =>
  (value.plugins ?? []).map((plugin) => plugin.name);

const composed = zudoDoc({ ...settings, port: 4892, onBrokenMarkdownLinks: "warn" });
const withPackageRoutes = zudoDoc({
  ...settings,
  port: 4892,
  onBrokenMarkdownLinks: "warn",
  packageOwnedRoutes: true,
});

describe("zudo-doc preset composition discarded by plugins: []", () => {
  it("names the plugins the app's own composition drops", () => {
    expect(pluginNames(composed)).toEqual([
      "@takazudo/zudo-doc/plugins/doc-sources",
      "@takazudo/zudo-doc/plugins/search-index",
      "@takazudo/zudo-doc/plugins/theme-packs",
      "@takazudo/zudo-doc/plugins/img-src-check",
    ]);
    expect(config.plugins).toEqual([]);
  });

  it("adds only the routes plugin when package-owned routes are on", () => {
    expect(pluginNames(withPackageRoutes)).toEqual([
      "@takazudo/zudo-doc/plugins/routes",
      ...pluginNames(composed),
    ]);
  });

  it("keeps the runtime-relevant fields identical once plugins are removed", () => {
    for (const variant of [composed, withPackageRoutes]) {
      expect(variant).toMatchObject({ port: 4892, base: "/", trailingSlash: true });
      expect(variant.collections?.[0]).toMatchObject({ name: "docs", path: "src/content/docs" });
      expect(variant.markdown?.features?.headingIds).toEqual({ strategy: "hierarchical" });
    }
    const { plugins: _dropped, ...runtime } = composed;
    expect(config).toEqual({ ...runtime, plugins: [] });
  });
});
