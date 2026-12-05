#!/usr/bin/env python3
"""Renders docs/USER_GUIDE.md to a compact A4 docs/USER_GUIDE.pdf with headless Chrome.

Usage: scripts/guide-pdf.py   (needs google-chrome or chromium on PATH)
"""
import html, re, shutil, subprocess, sys, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CSS = """@page{size:A4;margin:11mm 13mm}body{font-family:'Liberation Sans',Arial,sans-serif;font-size:8.9pt;line-height:1.3;color:#1d1d1f}
h1{font-size:15pt;margin:0 0 3pt}h2{font-size:10.5pt;margin:7pt 0 2pt;color:#0a5fd0}h3{font-size:9.5pt;margin:5pt 0 1pt}p{margin:2pt 0}
table{border-collapse:collapse;width:100%;margin:3pt 0}th,td{border:0.5pt solid #ccc;padding:1.5pt 4pt;text-align:left;vertical-align:top}th{background:#f2f2f5}
code{font-family:'DejaVu Sans Mono',monospace;font-size:8pt;background:#f2f2f5;padding:0 2pt}ul{margin:2pt 0;padding-left:14pt}"""


def inline(t):
    t = html.escape(t, quote=False)
    t = re.sub(r"`([^`]+)`", r"<code>\1</code>", t)
    return re.sub(r"\*\*([^*]+)\*\*", r"<b>\1</b>", t)


def to_html(md):
    out, para, lines, i = [], [], md.split("\n"), 0

    def flush():
        if para:
            out.append("<p>" + " ".join(inline(x) for x in para) + "</p>")
            para.clear()

    cells = lambda r: [c.strip() for c in r.strip().strip("|").split("|")]
    while i < len(lines):
        line = lines[i]
        if line.startswith("#"):
            flush()
            n = len(line) - len(line.lstrip("#"))
            out.append(f"<h{n}>{inline(line[n:].strip())}</h{n}>")
        elif line.startswith("|"):
            flush()
            rows = []
            while i < len(lines) and lines[i].startswith("|"):
                rows.append(lines[i])
                i += 1
            t = "<table><tr>" + "".join(f"<th>{inline(c)}</th>" for c in cells(rows[0])) + "</tr>"
            for r in rows[2:]:
                t += "<tr>" + "".join(f"<td>{inline(c)}</td>" for c in cells(r)) + "</tr>"
            out.append(t + "</table>")
            continue
        elif line.startswith("- "):
            flush()
            items = []
            while i < len(lines) and lines[i].startswith("- "):
                items.append(lines[i][2:])
                i += 1
            out.append("<ul>" + "".join(f"<li>{inline(x)}</li>" for x in items) + "</ul>")
            continue
        elif not line.strip():
            flush()
        else:
            para.append(line)
        i += 1
    flush()
    return f"<!doctype html><meta charset=utf-8><style>{CSS}</style>" + "\n".join(out)


def main():
    chrome = shutil.which("google-chrome") or shutil.which("chromium")
    if not chrome:
        sys.exit("google-chrome or chromium is required")
    with tempfile.TemporaryDirectory() as tmp:
        page = Path(tmp) / "guide.html"
        page.write_text(to_html((ROOT / "docs/USER_GUIDE.md").read_text()))
        subprocess.run([chrome, "--headless", "--no-sandbox", "--disable-gpu", "--no-pdf-header-footer",
                        f"--print-to-pdf={ROOT / 'docs/USER_GUIDE.pdf'}", str(page)],
                       check=True, capture_output=True)


if __name__ == "__main__":
    main()
