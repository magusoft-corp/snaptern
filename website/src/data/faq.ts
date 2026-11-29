export const faq = [
  {
    q: 'Is Snaptern free?',
    a: 'Yes. Snaptern is free and open-source software under the GNU General Public License v3. There is no paid tier, account or trial.',
  },
  {
    q: 'Does Snaptern upload my screenshots or recordings?',
    a: 'No. Capture, editing, OCR, background removal and video export all run on your computer. The only network request the app makes on its own is an optional daily check for a new version on GitHub, which you can turn off in Settings.',
  },
  {
    q: 'Which systems does Snaptern run on?',
    a: 'macOS 13 or later (Apple silicon and Intel), Windows 10 22H2 and Windows 11 (x64 and ARM64), and Linux with glibc 2.35 or later (x64 and aarch64), including GNOME and KDE on Wayland.',
  },
  {
    q: 'Can Snaptern read text from screenshots?',
    a: 'Yes. Text in every screenshot is recognized automatically with PaddleOCR, so you can select and copy it. English and European languages work out of the box; Chinese, Japanese and Korean need extra models. It also reads QR codes and can black out emails, phone numbers and card numbers.',
  },
  {
    q: 'Can I edit screen recordings?',
    a: 'Yes. Recordings open in a video editor where you can trim and cut, add timed arrows, boxes, text and blur, add a backdrop, zooms, a smooth cursor with click effects, a webcam bubble and keyboard shortcuts, then export MP4, WebM or GIF.',
  },
  {
    q: 'Can AI agents use Snaptern?',
    a: 'Yes. Every package includes snaptern-cli and snaptern-mcp, a Model Context Protocol server. Claude Code, Claude Desktop, Cursor and other MCP clients can take screenshots, capture web pages, annotate images, run OCR and edit videos with it, all offline.',
  },
  {
    q: 'Why does my system warn me when I open Snaptern?',
    a: 'The packages are not yet signed with a paid certificate. On macOS, right-click the app and choose Open the first time; on Windows, choose More info and then Run anyway.',
  },
  {
    q: 'Can I keep editing a screenshot later?',
    a: 'Yes. Save it as a .snaptern project (Shift+Cmd+S, or Ctrl+Shift+S on Windows and Linux) and every annotation stays editable.',
  },
];
