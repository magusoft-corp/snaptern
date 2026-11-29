import { u } from './url';
import { site } from '../data/site';

export function ogSlug(pathname: string): string {
  const clean = pathname.replace(/^\/+|\/+$/g, '');
  return clean === '' ? 'index' : clean;
}

export function absolute(path: string, base: URL | undefined): string {
  return new URL(u(path), base ?? 'https://snaptern.vercel.app').href;
}

export function softwareApplication(base: URL | undefined) {
  return {
    '@context': 'https://schema.org',
    '@type': 'SoftwareApplication',
    name: site.name,
    description: site.description,
    url: absolute('/', base),
    downloadUrl: site.latestUrl,
    applicationCategory: 'MultimediaApplication',
    applicationSubCategory: 'Screenshot and screen recording',
    operatingSystem: 'macOS 13+, Windows 10, Windows 11, Linux',
    softwareVersion: site.version,
    datePublished: site.releaseDate ? site.releaseDate.slice(0, 10) : undefined,
    license: site.licenseUrl,
    isAccessibleForFree: true,
    image: absolute('/og/index.png', base),
    screenshot: absolute('/og/index.png', base),
    offers: { '@type': 'Offer', price: '0', priceCurrency: 'USD' },
    author: { '@type': 'Organization', name: site.author, url: 'https://github.com/magusoft-corp' },
    codeRepository: site.repo,
    sameAs: [site.repo],
  };
}

export function breadcrumbs(items: { name: string; path: string }[], base: URL | undefined) {
  return {
    '@context': 'https://schema.org',
    '@type': 'BreadcrumbList',
    itemListElement: items.map((item, i) => ({
      '@type': 'ListItem',
      position: i + 1,
      name: item.name,
      item: absolute(item.path, base),
    })),
  };
}
