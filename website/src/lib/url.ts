// Site-relative paths in the source are written from the root ("/docs/"). `u` adds the
// deployment's base path (BASE_PATH, e.g. "/snaptern" on GitHub Pages; "/" on Vercel).
const BASE = import.meta.env.BASE_URL.replace(/\/$/, '');

export function u(path: string): string {
  if (!path.startsWith('/') || path.startsWith('//')) return path;
  if (BASE && (path === BASE || path.startsWith(`${BASE}/`))) return path;
  return `${BASE}${path}`;
}

/** The path without the base, as written in the source. */
export function logical(pathname: string): string {
  if (BASE && pathname.startsWith(BASE)) return pathname.slice(BASE.length) || '/';
  return pathname;
}
