import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import satori from 'satori';
import sharp from 'sharp';
import { Resvg } from '@resvg/resvg-js';

const root = process.cwd();
type Node = { type: string; props: Record<string, unknown> };
const h = (type: string, style: Record<string, unknown>, children?: unknown, extra: Record<string, unknown> = {}): Node => ({
  type,
  props: { style, children, ...extra },
});

let assets: Promise<{ fonts: { name: string; data: Buffer; weight: 400 | 600 | 700; style: 'normal' }[]; shot: string; icon: string }> | undefined;

function loadAssets() {
  assets ??= (async () => {
    const font = (f: string) => readFile(join(root, 'src/og-fonts', f));
    const [regular, semibold, bold, shot, icon] = await Promise.all([
      font('Inter-Regular.ttf'),
      font('Inter-SemiBold.ttf'),
      font('Inter-Bold.ttf'),
      sharp(join(root, 'src/assets/screens/editor-backdrop-wallpaper.png')).resize(880).png().toBuffer(),
      sharp(join(root, 'src/assets/icon-512.png')).resize(112).png().toBuffer(),
    ]);
    return {
      fonts: [
        { name: 'Inter', data: regular, weight: 400, style: 'normal' },
        { name: 'Inter', data: semibold, weight: 600, style: 'normal' },
        { name: 'Inter', data: bold, weight: 700, style: 'normal' },
      ],
      shot: `data:image/png;base64,${shot.toString('base64')}`,
      icon: `data:image/png;base64,${icon.toString('base64')}`,
    };
  })();
  return assets;
}

export async function renderOg(title: string, eyebrow: string): Promise<Buffer> {
  const { fonts, shot, icon } = await loadAssets();
  const tree = h(
    'div',
    {
      width: 1200,
      height: 630,
      display: 'flex',
      position: 'relative',
      overflow: 'hidden',
      fontFamily: 'Inter',
      color: '#ffffff',
      backgroundImage: 'linear-gradient(135deg, #4679fa 0%, #2a4bcc 45%, #1b1850 100%)',
    },
    [
      h(
        'div',
        { display: 'flex', flexDirection: 'column', width: 640, padding: '64px 0 56px 72px', justifyContent: 'space-between' },
        [
          h('div', { display: 'flex', alignItems: 'center', gap: 18 }, [
            h('img', { width: 56, height: 56 }, undefined, { src: icon, width: 56, height: 56 }),
            h('div', { fontSize: 34, fontWeight: 700, letterSpacing: -0.5 }, 'Snaptern'),
          ]),
          h('div', { display: 'flex', flexDirection: 'column', gap: 18 }, [
            h('div', { fontSize: 24, fontWeight: 600, color: '#bcd0ff' }, eyebrow),
            h('div', { fontSize: title.length > 40 ? 50 : 60, fontWeight: 700, lineHeight: 1.08, letterSpacing: -1.5 }, title),
          ]),
          h('div', { fontSize: 22, color: '#d6e0ff' }, 'Free · Open source · Offline · macOS, Windows, Linux'),
        ],
      ),
      h(
        'div',
        {
          position: 'absolute',
          left: 690,
          top: 120,
          width: 760,
          height: 475,
          display: 'flex',
          borderRadius: 18,
          overflow: 'hidden',
          boxShadow: '0 30px 60px rgba(0,0,0,0.45)',
          border: '1px solid rgba(255,255,255,0.25)',
        },
        h('img', { width: 760, height: 475 }, undefined, { src: shot, width: 760, height: 475 }),
      ),
    ],
  );
  const svg = await satori(tree as never, { width: 1200, height: 630, fonts });
  return new Resvg(svg, { fitTo: { mode: 'width', value: 1200 } }).render().asPng();
}
