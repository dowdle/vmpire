#!/usr/bin/python3
"""Builds the User's Guide PDF from docs/USERS-GUIDE.md.

The Markdown becomes one HTML page (python3-markdown) with a cover and print
styles, which Google Chrome or Chromium prints to PDF. Run from anywhere:

    docs/build-pdf.py                     docs/VMpire-Users-Guide-VERSION.pdf
    docs/build-pdf.py --build 1.4.test    target/VMpire-Users-Guide-VERSION-1.4.test.pdf
    docs/build-pdf.py --roadmap           copies ROADMAP.md into the guide

The version is the one the guide names. The first form is the guide in the
repository: it replaces the one of an earlier version there, and README.md's
link to it. The second goes with a test build, which the cover names too.
The guide's last chapter is a copy of ROADMAP.md, which the third form
makes; the others refuse to build while that copy is out of date.
Needs python3-markdown and google-chrome or chromium.

SPDX-License-Identifier: GPL-3.0-or-later
"""

import argparse
import html
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

import markdown

DOCS = pathlib.Path(__file__).resolve().parent
SOURCE = DOCS / "USERS-GUIDE.md"
README = DOCS.parent / "README.md"
ROADMAP = DOCS.parent / "ROADMAP.md"
ROADMAP_HEADING = "## 13. Roadmap"
ROADMAP_INTRO = """What is planned, and how much of it is done: a copy of `ROADMAP.md` in
VMpire's repository, as it was for this version. Done parts name the
version that brought them, from 0.6.0 on; the release notes in
[chapter 12](#12-release-notes) say more about each. Plans change as the
work goes on."""
NAME = "VMpire-Users-Guide"

CSS = """
@page { size: Letter; margin: 0.8in 0.85in 0.85in 0.85in;
        @bottom-center { content: counter(page); font: 9pt Cantarell, 'Noto Sans', sans-serif; color: #6b7280; }
        @top-right { content: "VMpire User's Guide"; font: 8.5pt Cantarell, 'Noto Sans', sans-serif; color: #9aa1ab; } }
@page :first { margin: 0; @bottom-center { content: none; } @top-right { content: none; } }
html { font: 10.5pt/1.5 'Noto Sans', Cantarell, 'DejaVu Sans', sans-serif; color: #1f2328; }
body { margin: 0; }
.cover { height: 11in; box-sizing: border-box; padding: 2.6in 1in 1in; text-align: center; break-after: page;
         background: linear-gradient(180deg, #ffffff 0%, #ffffff 62%, #f2f4f7 100%); }
.cover img { width: 5.4in; }
.cover h1 { font: 700 30pt Cantarell, sans-serif; margin: .55in 0 .1in; border: 0; color: #14171c; }
.cover .sub { font-size: 13pt; color: #4b5563; margin: 0; }
.cover .meta { position: absolute; left: 0; right: 0; top: 9.4in; font-size: 10pt; color: #6b7280; }
.cover .bar { width: 1.3in; height: 5px; margin: .35in auto 0; border-radius: 3px;
              background: linear-gradient(90deg, #e0261b 0 50%, #1f63e0 50% 100%); }
.toc { break-after: page; }
.toc h2 { margin-top: 0; }
.toc ul { list-style: none; margin: 0; padding: 0; }
.toc li.ch { margin-top: .55em; break-inside: avoid-page; }
.toc li.ch > a { font-weight: 600; font-size: 11pt; }
.toc li.ch > ul { padding-left: 1.7em; font-size: 9.8pt; line-height: 1.5; }
.toc a { display: flex; align-items: baseline; color: #1f2328; text-decoration: none; }
.toc .dots { flex: 1; margin: 0 .4em; border-bottom: 1px dotted #b6bcc4; }
.toc .pg { min-width: 1.8em; text-align: right; color: #4b5563; }
h1, h2, h3 { font-family: Cantarell, 'Noto Sans', sans-serif; color: #14171c; line-height: 1.25; break-after: avoid; }
h2 { font-size: 19pt; margin: 0 0 .5em; padding-bottom: .25em; border-bottom: 3px solid;
     border-image: linear-gradient(90deg, #e0261b 0 8%, #1f63e0 8% 16%, #d0d4da 16% 100%) 1; }
h2.chapter { break-before: page; }
h3 { font-size: 13pt; margin: 1.5em 0 .4em; }
p, li { orphans: 3; widows: 3; }
p:has(+ pre), p:has(+ table), p:has(+ p > img:only-child) { break-after: avoid; }
a { color: #1f63e0; text-decoration: none; }
code { font: 9pt 'Noto Sans Mono', 'DejaVu Sans Mono', monospace; background: #f2f4f7; padding: .1em .3em; border-radius: 3px; }
pre { background: #f5f6f8; border: 1px solid #e2e5e9; border-left: 4px solid #1f63e0; border-radius: 4px;
      padding: .6em .9em; overflow: hidden; white-space: pre-wrap; break-inside: avoid; }
pre code { background: none; padding: 0; font-size: 8.6pt; line-height: 1.45; }
table { border-collapse: collapse; width: 100%; margin: .8em 0 1em; font-size: 9.4pt; break-inside: auto; }
tr { break-inside: avoid; }
th { background: #14171c; color: #fff; text-align: left; font-weight: 600; }
th, td { padding: .4em .6em; vertical-align: top; border: 1px solid #d9dde3; }
tr:nth-child(even) td { background: #f7f8fa; }
blockquote { margin: 1em 0; padding: .5em 1em; background: #eef3fd; border-left: 4px solid #1f63e0; border-radius: 4px; }
blockquote p { margin: .2em 0; }
img { max-width: 100%; max-height: 8.3in; box-sizing: border-box; }
p.figure, p:has(> img:only-child) { text-align: center; margin: 1em 0; break-inside: avoid; }
p.figure img, p:has(> img:only-child) img { border: 1px solid #d0d4da; border-radius: 6px; box-shadow: 0 2px 8px rgb(0 0 0 / 12%); }
p.diagram img { border: 0 !important; box-shadow: none !important; }
hr { display: none; }
"""


def roadmap_chapter():
    """ROADMAP.md as the guide's last chapter: its title dropped, its stages
    numbered sections, and its indents one space deeper, since Python's
    Markdown takes a nested list only from four spaces (GitHub, from three)."""
    lines = ROADMAP.read_text().rstrip("\n").split("\n")
    assert lines[0].startswith("# "), "ROADMAP.md starts with its title"
    out, section = [], 0
    for line in lines[1:]:
        if line.startswith("## "):
            section += 1
            line = f"### 13.{section} {line[3:]}"
        elif line.startswith(" "):
            line = " " + line
        out.append(line)
    return f"{ROADMAP_HEADING}\n\n{ROADMAP_INTRO}\n" + "\n".join(out) + "\n"


def update_roadmap():
    text = SOURCE.read_text()
    at = text.find(f"\n{ROADMAP_HEADING}\n")
    if at < 0:
        sys.exit(f"USERS-GUIDE.md has no '{ROADMAP_HEADING}' chapter, which must come last")
    SOURCE.write_text(text[:at + 1] + roadmap_chapter())
    print(SOURCE)


def find_pages(pdf, headings):
    """The page of each heading, by its id: each is looked for, in order, as
    the start of a line of the PDF's text, from the first chapter's page on
    (the contents name them all too)."""
    text = subprocess.run(["pdftotext", "-enc", "UTF-8", str(pdf), "-"], check=True,
                          capture_output=True, text=True).stdout.split("\f")
    lines = [[" ".join(l.split()) for l in t.split("\n")] for t in text]

    def at(n, name):
        return any(l.startswith(name) for l in lines[n])

    names = [" ".join(html.unescape(h["name"]).split())[:40] for h in headings]
    n = next((i for i in range(2, len(lines)) if at(i, names[0]) and not at(i, "Contents")), None)
    pages = {}
    for h, name in zip(headings, names):
        while n is not None and n < len(lines) and not at(n, name):
            n += 1
        if n is None or n >= len(lines):
            sys.exit(f"cannot find the page of '{name}' in the PDF")
        pages[h["id"]] = n + 1
    return pages


def main():
    p = argparse.ArgumentParser(description="Builds the User's Guide PDF.")
    p.add_argument("--build", metavar="N.test", help="a test build's number, for the name and the cover")
    p.add_argument("--roadmap", action="store_true", help="copy ROADMAP.md into the guide's last chapter, and stop")
    args = p.parse_args()
    if args.roadmap:
        return update_roadmap()
    build = args.build
    if build and not re.fullmatch(r"[0-9A-Za-z.]+", build):
        p.error("--build is a number such as 1.4.test")
    text = SOURCE.read_text()
    if not text.endswith("\n" + roadmap_chapter()):
        sys.exit("The guide's roadmap chapter differs from ROADMAP.md: run docs/build-pdf.py --roadmap")
    # The cover replaces the Markdown's title block (logo, title, version,
    # licence, contents), which is for reading on GitHub.
    head, body = text.split("\n---\n", 1)
    version = re.search(r"^Version .*$", head, re.M).group(0)
    number = re.match(r"Version (\d+(?:\.\d+)+)", version).group(1)
    if build:
        version = version.replace(number, f"{number}-{build}", 1)
        output = DOCS.parent / "target" / f"{NAME}-{number}-{build}.pdf"
        output.parent.mkdir(exist_ok=True)
    else:
        output = DOCS / f"{NAME}-{number}.pdf"
    md = markdown.Markdown(extensions=["tables", "fenced_code", "toc", "attr_list", "md_in_html"])
    html_body = md.convert(body)
    # Each numbered chapter starts a page.
    html_body = re.sub(r'<h2 id="(\d+-)', r'<h2 class="chapter" id="\1', html_body)
    html_body = html_body.replace('<p><img alt="How the pieces', '<p class="figure diagram"><img alt="How the pieces')
    html_body = html_body.replace('<p><img alt="Tab completion', '<p class="figure diagram"><img alt="Tab completion')
    # The contents list every chapter and section, as links, with their
    # pages. Chrome cannot number them itself, so the guide is printed
    # twice: the pages found in the first PDF go into the second.
    chapters = [t for t in md.toc_tokens if t["level"] == 2]
    headings = [h for c in chapters for h in [c] + [s for s in c["children"] if s["level"] == 3]]

    def page(pages):
        def entry(h):
            n = pages.get(h["id"], "")
            return (f'<a href="#{h["id"]}"><span class="t">{h["name"]}</span>'
                    f'<span class="dots"></span><span class="pg">{n}</span></a>')
        toc = "".join(
            f'<li class="ch">{entry(c)}'
            + ("<ul>" + "".join(f"<li>{entry(s)}</li>" for s in c["children"] if s["level"] == 3) + "</ul>"
               if c["children"] else "")
            + "</li>" for c in chapters)
        return f"""<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><base href="{DOCS.as_uri()}/">
<title>VMpire User's Guide</title><style>{CSS}</style></head><body>
<section class="cover">
  <img src="../data/logo/vmpire-wordmark-flat.png" alt="VMpire">
  <div class="bar"></div>
  <h1>User's Guide</h1>
  <p class="sub">KVM virtual machines for servers and desktops, from a web browser</p>
  <p class="meta">{version}<br>https://github.com/dowdle/vmpire<br>
  Free software under the GNU General Public License, version 3 or later</p>
</section>
<section class="toc"><h2>Contents</h2><ul>{toc}</ul></section>
{html_body}
</body></html>"""

    chrome = shutil.which("google-chrome") or shutil.which("chromium-browser") or shutil.which("chromium")
    if not chrome:
        sys.exit("needs google-chrome or chromium")
    if not shutil.which("pdftotext"):
        sys.exit("needs pdftotext (poppler-utils)")
    with tempfile.TemporaryDirectory() as tmp:
        def pdf(html_text, to):
            page_file = pathlib.Path(tmp) / "guide.html"
            page_file.write_text(html_text)
            subprocess.run([chrome, "--headless", "--disable-gpu", "--no-sandbox", f"--user-data-dir={tmp}/profile",
                            "--no-pdf-header-footer", "--allow-file-access-from-files",
                            "--run-all-compositor-stages-before-draw", "--virtual-time-budget=5000",
                            f"--print-to-pdf={to}", page_file.as_uri()],
                           check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

        first = pathlib.Path(tmp) / "first.pdf"
        pdf(page({h["id"]: "000" for h in headings}), first)
        pages = find_pages(first, headings)
        pdf(page(pages), output)
        if find_pages(output, headings) != pages:
            sys.exit("the pages moved between the two printings: the contents' page numbers are wrong")
    if not build:
        for old in DOCS.glob(f"{NAME}*.pdf"):
            if old != output:
                old.unlink()
        README.write_text(re.sub(rf"{NAME}[-.0-9]*\.pdf", output.name, README.read_text()))
    print(output)


if __name__ == "__main__":
    main()
