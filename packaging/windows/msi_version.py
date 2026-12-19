#!/usr/bin/env python3
"""Print the MSI version for a Cargo version.

Usage: msi_version.py 0.6.0-beta.1   (prints 0.6.201)

An MSI version has numbers only, and Windows compares only the first three
fields: major (max 255), minor (max 255), and build (max 65535). The build
field holds the patch number and the pre-release stage, so a newer test
build always replaces an older one:

    build = patch * 1000 + stage
    stage = 100 + N for alpha.N, 200 + N for beta.N, 300 + N for rc.N,
            999 for a final version (N from 1 to 99)

Examples: 0.6.0-beta.1 -> 0.6.201, 0.6.0-rc.2 -> 0.6.302, 0.6.0 -> 0.6.999,
0.6.1 -> 0.6.1999. The patch number can be 64 at most.
"""

import re
import sys

CARGO_VERSION = re.compile(
    r"^(?P<major>\d+)\.(?P<minor>\d+)\.(?P<patch>\d+)"
    r"(?:-(?P<stage>alpha|beta|rc)\.(?P<number>\d+))?$"
)
STAGE_BASE = {"alpha": 100, "beta": 200, "rc": 300}
FINAL_STAGE = 999


def msi_version(cargo_version):
    """Return the MSI version, or raise ValueError if MSI cannot hold it."""
    match = CARGO_VERSION.match(cargo_version)
    if not match:
        raise ValueError(f"{cargo_version}: use X.Y.Z or X.Y.Z-(alpha|beta|rc).N")
    major, minor, patch = (int(match[name]) for name in ("major", "minor", "patch"))
    if major > 255 or minor > 255 or patch > 64:
        raise ValueError(f"{cargo_version}: MSI needs major and minor <= 255 and patch <= 64")
    if match["stage"]:
        number = int(match["number"])
        if not 1 <= number <= 99:
            raise ValueError(f"{cargo_version}: the pre-release number must be 1 to 99")
        stage = STAGE_BASE[match["stage"]] + number
    else:
        stage = FINAL_STAGE
    return f"{major}.{minor}.{patch * 1000 + stage}"


def self_test():
    assert msi_version("0.6.0-alpha.3") == "0.6.103"
    assert msi_version("0.6.0-beta.1") == "0.6.201"
    assert msi_version("0.6.0-rc.2") == "0.6.302"
    assert msi_version("0.6.0") == "0.6.999"
    assert msi_version("1.0.64") == "1.0.64999"
    for bad in ("0.6", "0.6.0-beta", "0.6.0-dev.1", "0.6.0-beta.0", "0.6.0-rc.100", "256.0.0", "0.0.65"):
        try:
            msi_version(bad)
        except ValueError:
            continue
        raise AssertionError(f"{bad} must be refused")


def main():
    self_test()
    try:
        print(msi_version(sys.argv[1]))
    except ValueError as error:
        sys.exit(str(error))


if __name__ == "__main__":
    main()
