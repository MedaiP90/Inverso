#!/usr/bin/env python3
"""Write the AppStream metainfo with a <releases> list made from CHANGELOG.md.

Usage: metainfo_releases.py CHANGELOG.md TEMPLATE.metainfo.xml > OUT.metainfo.xml

The template must contain one "<releases/>" line. The changelog must use the
Keep a Changelog format: "## [1.2.3] - 2026-12-19" headings, "### Added"
sub-headings, and "- " list items that can continue on indented lines.
"""

import re
import sys
from html import escape

RELEASE_HEADING = re.compile(r"^## \[(?P<version>[^\]]+)\] - (?P<date>\d{4}-\d{2}-\d{2})\s*$")
LINK_REFERENCE = re.compile(r"^\[[^\]]+\]: ")


def parse_releases(changelog):
    """Return (version, date, blocks) per release, newest first.

    A block is ("p", text) or ("ul", [items]). "[Unreleased]" has no date and is skipped.
    """
    releases = []
    blocks = None
    paragraph = []

    def flush_paragraph():
        if paragraph and blocks is not None:
            blocks.append(("p", " ".join(paragraph)))
        paragraph.clear()

    for raw in changelog.splitlines():
        line = raw.strip()
        heading = RELEASE_HEADING.match(raw)
        if heading:
            flush_paragraph()
            blocks = []
            releases.append((heading["version"], heading["date"], blocks))
        elif raw.startswith("## "):
            flush_paragraph()
            blocks = None
        elif blocks is None or LINK_REFERENCE.match(raw):
            continue
        elif raw.startswith("### "):
            flush_paragraph()
            blocks.append(("p", raw[4:].strip() + ":"))
        elif raw.startswith("- "):
            flush_paragraph()
            if not blocks or blocks[-1][0] != "ul":
                blocks.append(("ul", []))
            blocks[-1][1].append(line[2:])
        elif not line:
            flush_paragraph()
        elif raw.startswith(" ") and blocks and blocks[-1][0] == "ul" and not paragraph:
            blocks[-1][1][-1] += " " + line
        else:
            paragraph.append(line)
    flush_paragraph()
    return releases


def text(markdown):
    """Escape for XML; AppStream 0.15 has no inline code, so drop the backticks."""
    return escape(markdown.replace("`", ""), quote=False)


def releases_xml(releases, indent="  "):
    lines = [f"{indent}<releases>"]
    for version, date, blocks in releases:
        kind = "development" if "-" in version else "stable"
        # AppStream sorts "1.2.0-beta.1" after "1.2.0", but "1.2.0~beta.1" before it.
        appstream_version = version.replace("-", "~", 1)
        lines.append(f'{indent}  <release version="{appstream_version}" date="{date}" type="{kind}">')
        lines.append(f"{indent}    <description>")
        for tag, content in blocks:
            if tag == "p":
                lines.append(f"{indent}      <p>{text(content)}</p>")
            else:
                lines.append(f"{indent}      <ul>")
                lines.extend(f"{indent}        <li>{text(item)}</li>" for item in content)
                lines.append(f"{indent}      </ul>")
        lines.append(f"{indent}    </description>")
        lines.append(f"{indent}  </release>")
    lines.append(f"{indent}</releases>")
    return "\n".join(lines)


def self_test():
    sample = (
        "## [Unreleased]\n\n- not released\n\n"
        "## [1.0.0-beta.1] - 2026-12-19\n\nIntro\ntext.\n\n### Added\n\n"
        "- One `a<b`\n  continued.\n- Two\n\n"
        "[1.0.0-beta.1]: https://example.com/compare\n"
    )
    releases = parse_releases(sample)
    assert releases == [
        ("1.0.0-beta.1", "2026-12-19",
         [("p", "Intro text."), ("p", "Added:"), ("ul", ["One `a<b` continued.", "Two"])]),
    ], releases
    assert '<release version="1.0.0~beta.1" date="2026-12-19" type="development">' in releases_xml(releases)
    assert "<li>One a&lt;b continued.</li>" in releases_xml(releases)


def main():
    self_test()
    changelog_path, template_path = sys.argv[1:3]
    with open(changelog_path, encoding="utf-8") as file:
        releases = parse_releases(file.read())
    if not releases:
        sys.exit(f"{changelog_path}: no release found")
    with open(template_path, encoding="utf-8") as file:
        template = file.read()
    if template.count("<releases/>") != 1:
        sys.exit(f"{template_path}: needs exactly one <releases/> line")
    sys.stdout.write(re.sub(r"^\s*<releases/>", lambda _: releases_xml(releases), template, flags=re.M))


if __name__ == "__main__":
    main()
