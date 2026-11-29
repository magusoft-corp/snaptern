// Regenerates src/data/releases.json from the local git tags (no network).
// Run `npm run releases` after tagging a release and commit the JSON.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const git = (...args) => execFileSync('git', args, { encoding: 'utf8' }).trim();
const out = fileURLToPath(new URL('../src/data/releases.json', import.meta.url));

const kinds = { feat: 'New', perf: 'Faster', fix: 'Fixed' };
const order = Object.values(kinds);
const tags = git('tag', '--list', 'v*', '--sort=v:refname').split('\n').filter(Boolean);

const releases = tags.map((tag, i) => {
  const range = i === 0 ? tag : `${tags[i - 1]}..${tag}`;
  const date = git('log', '-1', '--format=%cI', tag);
  const changes = git('log', '--no-merges', '--format=%s', range)
    .split('\n')
    .map((subject) => subject.match(/^(feat|fix|perf)(?:\(([^)]+)\))?!?:\s*(.+)$/))
    .filter(Boolean)
    .filter(([, , scope]) => !['ci', 'release', 'website'].includes(scope))
    .map(([, type, , text]) => ({ kind: kinds[type], text: text.charAt(0).toUpperCase() + text.slice(1) }))
    .sort((a, b) => order.indexOf(a.kind) - order.indexOf(b.kind));
  return { version: tag.replace(/^v/, ''), tag, date, changes };
});

releases.reverse();
writeFileSync(out, JSON.stringify(releases, null, 2) + '\n');
console.log(`Wrote ${releases.length} releases to ${out}`);
