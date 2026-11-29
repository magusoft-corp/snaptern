import { u } from '../../lib/url';
import rss from '@astrojs/rss';
import type { APIContext } from 'astro';
import releases from '../../data/releases.json';
import { site } from '../../data/site';

const escape = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

export function GET(context: APIContext) {
  return rss({
    title: 'Snaptern releases',
    description: 'New versions of Snaptern, the free and offline screenshot and screen-recording app.',
    site: context.site!,
    items: releases.map((r) => ({
      title: `Snaptern ${r.version}`,
      link: u(`/releases/#v${r.version}`),
      pubDate: new Date(r.date),
      description: `${r.changes.filter((c) => c.kind === 'New').length} new features, ${r.changes.filter((c) => c.kind !== 'New').length} fixes and improvements.`,
      content: ['New', 'Faster', 'Fixed']
        .map((k) => {
          const items = r.changes.filter((c) => c.kind === k);
          return items.length ? `<h3>${k}</h3><ul>${items.map((c) => `<li>${escape(c.text)}</li>`).join('')}</ul>` : '';
        })
        .join('') + `<p><a href="${site.releasesUrl}/tag/${r.tag}">Download from GitHub</a></p>`,
    })),
    customData: '<language>en</language>',
  });
}
