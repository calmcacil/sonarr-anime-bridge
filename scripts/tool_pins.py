"""Prepare development tool updates from the repository root."""

from difflib import unified_diff
from pathlib import Path
import re
import subprocess
import sys
import tomllib


MISE = Path("mise.toml")
MODULE = Path("go.mod")
VERSION = r"[0-9]+\.[0-9]+\.[0-9]+"


def version(value):
    if not isinstance(value, str) or not re.fullmatch(VERSION, value):
        raise ValueError(f"Expected an exact stable version, got {value!r}")
    return tuple(map(int, value.split(".")))


def replace_pin(text, name, current, latest):
    line = f'{name} = "{current}"'
    updated, count = re.subn(rf"^{re.escape(line)}$", f'{name} = "{latest}"', text, flags=re.MULTILINE)
    if count != 1:
        raise ValueError(f"Expected one exact pin in mise.toml: {line}")
    return updated


def patch():
    before = after = MISE.read_text()
    tools = tomllib.loads(before)["tools"]
    for name in ("python", "shellcheck", "gh"):
        latest = subprocess.check_output(
            ["mise", "latest", name, "--minimum-release-age", "7d"], text=True,
        ).strip()
        if version(latest) > version(tools[name]):
            after = replace_pin(after, name, tools[name], latest)
    sys.stdout.writelines(unified_diff(
        before.splitlines(True), after.splitlines(True), "a/mise.toml", "b/mise.toml",
    ))


def sync_go():
    builders = re.findall(
        rf"^FROM --platform=\$BUILDPLATFORM golang:({VERSION})-alpine@sha256:[0-9a-f]{{64}} AS builder$",
        Path("Dockerfile").read_text(), re.MULTILINE,
    )
    if len(builders) != 1:
        raise ValueError("Expected one digest-pinned Go Alpine builder in Dockerfile")
    target = builders[0]
    module = MODULE.read_text()
    mise = MISE.read_text()
    directives = re.findall(rf"^go ({VERSION})$", module, re.MULTILINE)
    if len(directives) != 1:
        raise ValueError("Expected one exact Go directive in go.mod")
    local = tomllib.loads(mise)["tools"]["go"]
    if max(version(directives[0]), version(local)) > version(target):
        raise ValueError(f"Builder Go {target} is older than a local pin; review the Dockerfile update")
    updated = replace_pin(mise, "go", local, target)
    if updated != mise:
        MISE.write_text(updated)
    if directives[0] != target:
        MODULE.write_text(re.sub(rf"^go {VERSION}$", f"go {target}", module, flags=re.MULTILINE))
    print(f"Dockerfile, go.mod and mise.toml agree on Go {target}")


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["patch"]:
            patch()
        elif sys.argv[1:] == ["sync-go"]:
            sync_go()
        else:
            sys.exit("usage: python3 scripts/tool_pins.py {patch|sync-go}")
    except (KeyError, OSError, ValueError, subprocess.CalledProcessError) as exc:
        sys.exit(f"Tool pin update failed: {exc}")
