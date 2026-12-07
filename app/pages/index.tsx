
import type { PageContext, StaticPropsContext } from "@takazudo/zfb/content";
import type { JSX } from "@takazudo/zfb/zudo-react/jsx-runtime";
import { getDocPageStaticProps } from "@takazudo/zudo-doc/route-context";
import DocsPage, { paths as docsPaths, type DocsPageProps } from "./docs/[[...slug]]";
import { settings } from "./lib/_route-context";

export const frontmatter = { title: "CCResDoc Resources" };

/** `/` is an SSR alias of the canonical `/docs/` document shell. */
export async function getStaticProps({
  content,
}: Pick<StaticPropsContext, "content">): Promise<{ props: DocsPageProps }> {
  const root = (await docsPaths({ content })).find(
    (item) => item.params.slug.length === 0,
  );
  if (!root) {
    throw new Error("The canonical /docs/ route is missing");
  }

  const prepared = await getDocPageStaticProps(
    { content, props: root.props as unknown as StaticPropsContext["props"] },
    settings,
  );
  return {
    props: { ...root.props, ...prepared.props, params: root.params } as DocsPageProps,
  };
}

export default function IndexPage(
  props: DocsPageProps,
  ctx: Pick<PageContext, "content">,
): Promise<JSX.Element> {
  return DocsPage(props, ctx);
}
