export const faq = [
  {
    q: 'Is Snaptern free?',
    a: 'Yes. Snaptern is free and open-source software under the GNU General Public License v3. There is no paid tier, account or trial.',
  },
  {
    q: 'Does Snaptern upload my screenshots or recordings?',
    a: 'Not on its own, and never your screenshots. Capture, editing, OCR, captions, background removal and video export all run on your computer. On its own, the app only checks GitHub once a day for a new version and downloads it, which you can turn off in Settings. The speech model for captions and the free music search go online only when you ask. One optional feature uploads part of a recording: Replace Voice sends the parts with speech to ElevenLabs, using your own ElevenLabs account and API key, after you agree to the upload. It never sends the picture.',
  },
  {
    q: 'Which systems does Snaptern run on?',
    a: 'macOS 13 or later (Apple silicon), Windows 10 22H2 and Windows 11 (x64 and ARM64), and Linux with glibc 2.35 or later (x64 and aarch64), including GNOME and KDE on Wayland.',
  },
  {
    q: 'Can Snaptern read text from screenshots?',
    a: 'Yes. Text in every screenshot is recognized automatically with PaddleOCR, so you can select and copy it. English and European languages work out of the box; Chinese, Japanese and Korean need extra models. It also reads QR codes and can black out emails, phone numbers and card numbers.',
  },
  {
    q: 'Can I edit screen recordings?',
    a: 'Yes. Recordings open in a video editor where you can trim and cut, add timed arrows, boxes, text and blur, add a backdrop, zooms, a smooth cursor with click effects, a webcam bubble and keyboard shortcuts, add captions, step notes and free music, then export MP4, WebM or GIF with subtitles.',
  },
  {
    q: 'Can AI agents use Snaptern?',
    a: 'Yes. Every package includes snaptern-cli and snaptern-mcp, a Model Context Protocol server. Claude Code, Claude Desktop, Cursor and other MCP clients can take screenshots, capture web pages, annotate images, run OCR and edit videos with it. The work happens on your computer, except replacing a voice, which uploads the speech to ElevenLabs with your own API key. Results go to the agent, which may send them to its AI provider.',
  },
  {
    q: 'Why does my system warn me when I open Snaptern?',
    a: 'The packages are not yet signed with a paid certificate. On macOS 13 and 14, right-click the app and choose Open the first time; on macOS 15 and later, open it once, then click Open Anyway in System Settings › Privacy & Security. On Windows, choose More info and then Run anyway.',
  },
  {
    q: 'Can I keep editing a screenshot later?',
    a: 'Yes. Save it as a .snaptern project (Shift+Cmd+S, or Ctrl+Shift+S on Windows and Linux) and every annotation stays editable.',
  },
];
