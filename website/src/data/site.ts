import releases from './releases.json';

export const site = {
  name: 'Snaptern',
  tagline: 'Screenshots and screen recordings, edited on your device',
  description:
    'Free, open-source screenshot and screen-recording app with an image and video editor, OCR and redaction. Fully offline on macOS, Windows and Linux.',
  repo: 'https://github.com/magusoft-corp/snaptern',
  releasesUrl: 'https://github.com/magusoft-corp/snaptern/releases',
  latestUrl: 'https://github.com/magusoft-corp/snaptern/releases/latest',
  issuesUrl: 'https://github.com/magusoft-corp/snaptern/issues',
  license: 'GPL-3.0-or-later',
  licenseUrl: 'https://www.gnu.org/licenses/gpl-3.0.html',
  author: 'Magusoft',
  version: releases[0]?.version ?? '0.0.0',
  releaseDate: releases[0]?.date ?? '',
};

export const platforms = [
  {
    id: 'macos',
    name: 'macOS',
    requirement: 'macOS 13 or later · Apple silicon and Intel',
    packages: '.dmg',
    docs: '/docs/install-macos/',
  },
  {
    id: 'windows',
    name: 'Windows',
    requirement: 'Windows 10 22H2 or 11 · x64 and ARM64',
    packages: '.msi installer or portable .zip',
    docs: '/docs/install-windows/',
  },
  {
    id: 'linux',
    name: 'Linux',
    requirement: 'glibc 2.35 or later · x64 and aarch64',
    packages: '.AppImage or .tar.gz',
    docs: '/docs/install-linux/',
  },
] as const;
