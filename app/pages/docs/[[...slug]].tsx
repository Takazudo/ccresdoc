// Host-owned dynamic route: plugins are intentionally disabled, so the package
// routes plugin injects nothing. All route data and rendering below are
// nevertheless provided by zudo-doc's public factories.
//
// `paths()` enumerates metadata only; `getStaticProps` prepares just the
// matched entry's document from the request's content view.

import type { PageContext, PathsContext, StaticPropsContext } from "@takazudo/zfb/content";
import type { JSX } from "@takazudo/zfb/zudo-react/jsx-runtime";
import type { DocPageBaseProps, DocRouteProps } from "@takazudo/zudo-doc/doc-page-props";
import { getDocPageStaticProps } from "@takazudo/zudo-doc/route-context";
import { loadPage } from "../lib/_chrome";
import { defaultLocale, settings } from "../lib/_route-context";

export const frontmatter = { title: "Docs" };

export type DocsRouteItem = {
  params: { slug: string[] };
  props: DocRouteProps;
};

export async function paths({ content }: PathsContext): Promise<DocsRouteItem[]> {
  const { routeCtx } = await loadPage(content);
  const locale = defaultLocale;
  const source = routeCtx.resolveNavSource(locale, undefined, {
    keepUnlisted: true,
  });

  return routeCtx
    .buildDocRouteEntries({ source, locale, routeSig: `docs;${locale}` })
    .map((item) => ({
      params: { slug: item.slugParams },
      props: item.props as DocRouteProps,
    }));
}

export const getStaticProps = (ctx: StaticPropsContext) =>
  getDocPageStaticProps(ctx, settings);

export type DocsPageProps = DocPageBaseProps & { params: { slug: string[] } };

export default async function DocsPage(
  props: DocsPageProps,
  { content }: Pick<PageContext, "content">,
): Promise<JSX.Element> {
  const { chrome } = await loadPage(content);
  return chrome.renderDocPage(props, {
    locale: defaultLocale,
    docHistoryContentDir: settings.docsDir,
  });
}
