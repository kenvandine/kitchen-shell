#!/usr/bin/env python3
#
# resize-seed.py GADGET_YAML SIZE
#
# (Also adds gadget defaults enabling Frame's daemons; see the end.)
#
# Set the size of the gadget's ubuntu-seed (the structure with role
# system-seed), for build.sh: the store gadgets' 1200M seed is too small
# for this appliance's snaps. Edits the text rather than round-tripping it
# through a YAML library, so nothing else in the gadget changes and PyYAML
# isn't needed. Explicit offsets of the structures after the seed are
# dropped, since they would overlap the larger seed; ubuntu-image lays
# those out right after it.
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

import re
import sys


def main():
    path, size = sys.argv[1:3]
    lines = open(path).read().split("\n")
    # Structures are the list items directly under a volume's
    # `structure:` key, whatever key each item happens to start with.
    starts = []
    indent = None
    for i, line in enumerate(lines):
        if re.match(r"\s*structure:\s*$", line):
            indent = None
            continue
        m = re.match(r"(\s*)- ", line)
        if m and (indent is None or len(m.group(1)) == indent):
            if indent is None and not any(
                re.match(r"\s*structure:\s*$", x) for x in lines[:i]
            ):
                continue
            indent = len(m.group(1))
            starts.append(i)
    if not starts:
        sys.exit(f"no structures in {path}")
    starts.append(len(lines))

    out = lines[: starts[0]]
    seen_seed = False
    for a, b in zip(starts, starts[1:]):
        block = lines[a:b]
        if not seen_seed and any(
            re.match(r"\s*role:\s*system-seed\s*$", line) for line in block
        ):
            seen_seed = True
            if not any(re.match(r"\s*size:", line) for line in block):
                sys.exit(f"system-seed structure in {path} has no size")
            block = [re.sub(r"^(\s*size:\s*).*$", r"\g<1>" + size, line) for line in block]
        elif seen_seed:
            block = [line for line in block if not re.match(r"\s*offset:", line)]
        out += block

    if not seen_seed:
        sys.exit(f"no system-seed structure in {path}")

    # Turn on Ubuntu Frame's and the OSK's daemons from first boot. Their
    # install hooks only do it when `snapctl model` says this is Core, and
    # that fails while seeding this image. Only when the gadget has no
    # defaults of its own; setup-device.sh sets them on first boot anyway.
    if not any(re.match(r"defaults:", line) for line in out):
        while out and not out[-1].strip():
            out.pop()
        out += [
            "",
            "# added by kitchen-shell's model/resize-seed.py",
            "defaults:",
            "  BPZbvWzvoMTrpec4goCXlckLe2IhfthK:  # ubuntu-frame",
            "    daemon: true",
            "  UaV8aeiyZzQMgUyRCwuJma4Q2IuxA99t:  # ubuntu-frame-osk",
            "    daemon: true",
            "  system:",
            "    journal:",
            "      persistent: true  # logs survive reboots and can be read off the disk",
            "",
        ]
    open(path, "w").write("\n".join(out))


if __name__ == "__main__":
    main()
