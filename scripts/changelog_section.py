#!/usr/bin/env python3
"""Print the CHANGELOG.md section of one version, for the release notes.

Usage: changelog_section.py CHANGELOG.md 0.6.0-beta.1

The changelog must use the Keep a Changelog format: "## [1.2.3] - 2026-12-19"
headings and "[1.2.3]: https://..." link references at the end. The output is
the Markdown text under the heading, without the heading and the link
references. The script stops with an error if the section is missing or empty,
so the release does not get empty notes.
"""

import re
import sys

LINK_REFERENCE = re.compile(r"^\[[^\]]+\]: ")


def changelog_section(changelog, version):
    """Return the text of the version section, or raise ValueError."""
    heading = re.compile(rf"^## \[{re.escape(version)}\](?: - \d{{4}}-\d{{2}}-\d{{2}})?\s*$")
    lines = None
    for line in changelog.splitlines():
        if lines is None:
            if heading.match(line):
                lines = []
        elif line.startswith("## ") or LINK_REFERENCE.match(line):
            break
        else:
            lines.append(line)
    if lines is None:
        raise ValueError(f"no section '## [{version}]' in the changelog")
    section = "\n".join(lines).strip()
    if not section:
        raise ValueError(f"the section '## [{version}]' is empty")
    return section


def self_test():
    sample = (
        "# Changelog\n\n## [Unreleased]\n\n- not released\n\n"
        "## [1.0.0] - 2026-12-20\n\nFinal.\n\n### Fixed\n\n- A bug\n  continued.\n\n"
        "## [1.0.0-rc.1] - 2026-12-19\n\n### Added\n\n- First\n\n"
        "[1.0.0]: https://example.com/a\n[1.0.0-rc.1]: https://example.com/b\n"
    )
    # A section between two other sections.
    assert changelog_section(sample, "1.0.0") == "Final.\n\n### Fixed\n\n- A bug\n  continued.", sample
    # The last section stops at the link references.
    assert changelog_section(sample, "1.0.0-rc.1") == "### Added\n\n- First"
    # The last section of a file without link references stops at the end.
    assert changelog_section("## [0.1.0] - 2026-01-01\n- Only\n", "0.1.0") == "- Only"
    # "1.0.0" must not match "1.0.0-rc.1", and the dot is not a wildcard.
    for missing in ("1.0.1", "1.0.0-rc", "1x0x0"):
        try:
            changelog_section(sample, missing)
        except ValueError:
            continue
        raise AssertionError(f"{missing} must be missing")
    try:
        changelog_section("## [2.0.0] - 2026-01-01\n\n## [1.0.0] - 2025-01-01\n- x\n", "2.0.0")
    except ValueError:
        pass
    else:
        raise AssertionError("an empty section must be refused")


def main():
    self_test()
    if len(sys.argv) == 2 and sys.argv[1] == "--self-test":
        print("self-test passed")
        return
    changelog_path, version = sys.argv[1:3]
    with open(changelog_path, encoding="utf-8") as file:
        changelog = file.read()
    try:
        print(changelog_section(changelog, version))
    except ValueError as error:
        sys.exit(f"{changelog_path}: {error}")


if __name__ == "__main__":
    main()
