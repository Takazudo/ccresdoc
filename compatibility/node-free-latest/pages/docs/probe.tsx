import type { PageContext, PreparedEntry, StaticPropsContext } from "@takazudo/zfb/content";
import { mdxComponents } from "../_mdx-components";

type ProbeData = { title: string };
type ProbeProps = { prepared: PreparedEntry<ProbeData> | null };

export async function getStaticProps({ content }: StaticPropsContext): Promise<{ props: ProbeProps }> {
  const entry = await content.get<"docs", ProbeData>("docs", "probe");
  return { props: { prepared: entry ? await content.prepare<ProbeData>(entry.ref) : null } };
}

export default async function ProbeDocPage({ prepared }: ProbeProps, _ctx: PageContext) {
  if (!prepared) return <main><h1>Missing probe entry</h1></main>;
  return (
    <main>
      <h1>{prepared.meta.data.title}</h1>
      <prepared.Content components={mdxComponents} />
    </main>
  );
}
