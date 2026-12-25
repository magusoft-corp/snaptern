import { u } from '../lib/url';
import type { APIContext } from 'astro';
import { site, platforms } from '../data/site';
import { sidebar, docPath } from '../lib/docs';

export async function GET({ site: base }: APIContext) {
  const url = (p: string) => new URL(u(p), base).href;
  const groups = await sidebar();
  const lines = [
    `# ${site.name}`,
    '',
    `> ${site.description}`,
    '',
    `- Latest version: ${site.version}`,
    `- License: GNU GPL v3 or later; free, no account`,
    `- Platforms: ${platforms.map((p) => `${p.name} (${p.requirement})`).join('; ')}`,
    `- Download: ${site.latestUrl}`,
    `- Source code: ${site.repo}`,
    `- Privacy: capture, editing, OCR, captions and export run on the device; on its own it only checks GitHub for updates; the speech model download and the free music search happen only when the user asks; replacing a voice uploads the speech in a recording to ElevenLabs with the user's own API key, after they agree.`,
    '',
    ...groups.flatMap((g) => [
      `## ${g.section}`,
      '',
      ...g.items.map((d) => `- [${d.data.title}](${url(docPath(d))}): ${d.data.description}`),
      '',
    ]),
    '## Optional',
    '',
    `- [Download](${url('/download/')}): packages and requirements per operating system`,
    `- [Privacy](${url('/privacy/')}): what stays on the device and when Snaptern goes online`,
    `- [Releases](${url('/releases/')}): changelog of every version`,
    `- [Full documentation in one file](${url('/llms-full.txt')})`,
    '',
  ];
  return new Response(lines.join('\n'), { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
}
