import { defineConfig } from 'astro/config';
import sitemap from '@astrojs/sitemap';

// Public URL of the site. Set SITE_URL in Vercel (Project › Settings › Environment Variables)
// once a real domain exists; the default is a placeholder.
export const SITE_URL = (process.env.SITE_URL || 'https://snaptern.vercel.app').replace(/\/$/, '');

// Base path when the site is not at the domain root, e.g. "/snaptern" on GitHub Pages.
const BASE_PATH = (process.env.BASE_PATH || '/').replace(/\/?$/, '/');

export default defineConfig({
  site: SITE_URL,
  base: BASE_PATH,
  trailingSlash: 'always',
  build: { inlineStylesheets: 'always' },
  image: { layout: 'constrained', breakpoints: [480, 720, 960, 1280, 1600, 2048, 2560] },
  markdown: { shikiConfig: { themes: { light: 'github-light', dark: 'github-dark' } } },
  integrations: [sitemap({ filter: (page) => !page.includes('/404') })],
});
