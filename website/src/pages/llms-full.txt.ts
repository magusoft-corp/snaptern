import { u } from '../lib/url';
import type { APIContext } from 'astro';
import { site } from '../data/site';
import { faq } from '../data/faq';
import { sortedDocs, docPath } from '../lib/docs';

export async function GET({ site: base }: APIContext) {
  const docs = await sortedDocs();
  const parts = [
    `# ${site.name} — full documentation`,
    '',
    `> ${site.description}`,
    '',
    `Website: ${new URL(u('/'), base).href}`,
    `Source: ${site.repo}`,
    `Download: ${site.latestUrl}`,
    '',
    '## Frequently asked questions',
    '',
    ...faq.flatMap((f) => [`### ${f.q}`, '', f.a, '']),
    ...docs.flatMap((d) => [
      '---',
      '',
      `# ${d.data.title}`,
      '',
      `URL: ${new URL(u(docPath(d)), base).href}`,
      '',
      (d.body ?? '').replace(/^!\[.*\]\(.*\)\n?/gm, '').trim(),
      '',
    ]),
  ];
  return new Response(parts.join('\n'), { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
}
