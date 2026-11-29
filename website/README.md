# Snaptern website

The public site and documentation for Snaptern, built with [Astro](https://astro.build) as a fully static site.
It ships no client framework; a few small inline scripts handle the theme toggle, the OS-specific download button and the lazy-loaded search.

## Requirements

- Node.js 22 (22.23.4 or later, as required by Astro 7) and npm.

## Develop

```bash
cd website
npm ci
npm run dev          # http://localhost:4321
```

Search only works in a production build, because the Pagefind index is generated after `astro build`.

## Build and preview

```bash
npm run build        # astro check + astro build + pagefind index → dist/
npm run preview      # serves dist/ locally
```

The build:

- optimizes the screenshots in `src/assets/screens/` to AVIF and WebP at several widths;
- renders one Open Graph image per page at `/og/<path>.png` (satori + resvg, Inter from `src/og-fonts/`);
- writes `sitemap-index.xml`, `robots.txt`, `llms.txt`, `llms-full.txt` and the releases feed at `/releases/rss.xml`;
- indexes the docs (`data-pagefind-body`) with Pagefind into `dist/pagefind/`.

## Site URL

Canonical URLs, the sitemap, Open Graph tags and JSON-LD use `SITE_URL`.
The default, `https://snaptern.vercel.app`, is a **placeholder**: set `SITE_URL` to the real domain (without a trailing slash) in the Vercel project's environment variables, or when building elsewhere:

```bash
SITE_URL=https://snaptern.example.com npm run build
```

## Content

| What | Where |
|---|---|
| Docs pages (Markdown content collection) | `src/content/docs/*.md` — frontmatter: `title`, `description` (≤ 170 chars), `section`, `order`, optional `sidebarLabel` |
| Docs sections and their order | `sections` in `src/content.config.ts` |
| Landing page | `src/pages/index.astro` |
| FAQ (also emitted as FAQPage JSON-LD) | `src/data/faq.ts` |
| Name, links, platforms, version | `src/data/site.ts` |
| **Upcoming features ("Coming in 0.5")** | `src/data/upcoming.ts` — the only place unreleased features appear; set `released: true` when they ship, or empty `items` to hide them |
| Releases and RSS | `src/data/releases.json` |
| Screenshots | `src/assets/screens/` (copied from `docs/screenshots/`) |

The docs are a restructured port of `docs/USER_GUIDE.md` and `docs/AUTOMATION.md`.
When those files change, update the matching pages here; the website workflow builds on changes to `docs/**` as a reminder.

Refresh screenshots after regenerating them with `snaptern --screenshots docs/screenshots`:

```bash
for f in src/assets/screens/*.png; do cp "../docs/screenshots/$(basename "$f")" "$f"; done
```

### Releases

`src/data/releases.json` is generated from the local git tags and conventional commit subjects (`feat`, `perf`, `fix`), so the build never needs the network or a full git history.
After tagging a release, run:

```bash
npm run releases
```

and commit the updated JSON.

## Deploy to Vercel

1. Import the repository in Vercel.
2. Set **Root Directory** to `website`. Vercel detects Astro and uses `npm run build` with output `dist`.
3. Set **Node.js Version** to 22.x and add the `SITE_URL` environment variable.

`vercel.json` adds long-lived caching for hashed assets in `/_astro/`, a few security headers, and trailing-slash URLs that match the canonical links.

## Deploy to GitHub Pages

`.github/workflows/website.yml` builds and deploys the site to GitHub Pages on every push to `master` that touches `website/` or `docs/`, and on manual runs (Actions › Website › Run workflow; run it after publishing a release so the Releases page lists it).
It builds with `SITE_URL=https://<owner>.github.io` and `BASE_PATH=/<repo>`, so the site lives at `https://magusoft-corp.github.io/snaptern/`.
Write internal links in components from the root (`/docs/`) and wrap them in `u()` from `src/lib/url.ts`; in Markdown docs use relative links (`../capture/`).

## CI

`.github/workflows/website.yml` builds the site on pushes and pull requests that touch `website/**` or `docs/**`.
Pull requests only build; pushes to `master` also deploy to GitHub Pages.
