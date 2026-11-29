import { defineConfig } from 'astro/config';
import sitemap from '@astrojs/sitemap';

// Public URL of the site. Set SITE_URL in Vercel (Project › Settings › Environment Variables)
// once a real domain exists; the default is a placeholder.
export const SITE_URL = (process.env.SITE_URL || 'https://snaptern.vercel.app').replace(/\/$/, '');

export default defineConfig({
  site: SITE_URL,
  trailingSlash: 'always',
  build: { inlineStylesheets: 'always' },
  image: { layout: 'constrained', breakpoints: [480, 720, 960, 1280, 1600, 2048, 2560] },
  markdown: { shikiConfig: { themes: { light: 'github-light', dark: 'github-dark' } } },
  integrations: [sitemap({ filter: (page) => !page.includes('/404') })],
});
