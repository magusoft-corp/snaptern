import type { APIContext, GetStaticPaths } from 'astro';
import { renderOg } from '../../lib/og';
import { sortedDocs } from '../../lib/docs';

export const getStaticPaths = (async () => {
  const pages = [
    { slug: 'index', title: 'Screenshots and screen recordings, edited on your device', eyebrow: 'Free screenshot & screen recorder' },
    { slug: 'download', title: 'Download Snaptern', eyebrow: 'macOS · Windows · Linux' },
    { slug: 'privacy', title: 'Your screenshots never leave your computer', eyebrow: 'Privacy' },
    { slug: 'releases', title: 'Releases and changelog', eyebrow: 'What’s new' },
  ];
  const docs = (await sortedDocs()).map((d) => ({
    slug: d.id === 'index' ? 'docs' : `docs/${d.id}`,
    title: d.data.title,
    eyebrow: `Docs · ${d.data.section}`,
  }));
  return [...pages, ...docs].map((p) => ({ params: { slug: p.slug }, props: p }));
}) satisfies GetStaticPaths;

export async function GET({ props }: APIContext) {
  const png = await renderOg(props.title, props.eyebrow);
  return new Response(new Uint8Array(png), { headers: { 'Content-Type': 'image/png' } });
}
