// Server-side route payload for CCResDoc's plugin-free host-owned pages.
//
// zudo-doc normally serializes this payload through a virtual module emitted
// by its routes plugin. CCResDoc deliberately runs with `plugins: []`, so the
// host supplies the same serializable resources directly. The package builds
// the route context per request from the page's zfb content view
// (`loadPage(ctx.content)` in `_chrome.tsx`); nothing here reads content.

import type { RouteContextPayload } from "@takazudo/zudo-doc/route-context";
import { defaultColorSchemes } from "@takazudo/zudo-doc/color-schemes-defaults";
import { defaultTranslations } from "@takazudo/zudo-doc/i18n-defaults";
import themePackCatalog from "@takazudo/zudo-doc/catalog";
import { settings } from "@/config/settings";

export { settings };

type ThemePackRegistry = NonNullable<
  RouteContextPayload["themePackRegistry"]
>;

export const themePackRegistry = themePackCatalog.packs satisfies ThemePackRegistry;

export const defaultLocale = settings.defaultLocale;

export const payload = {
  settings,
  translations: defaultTranslations,
  tagVocabulary: [],
  colorSchemes: defaultColorSchemes,
  // The routes plugin normally resolves this browser-safe registry. CCResDoc's
  // host-owned routes recreate it from the public catalog without filesystem
  // access so the runtime remains node-free.
  themePackRegistry,
} satisfies RouteContextPayload<typeof settings>;
