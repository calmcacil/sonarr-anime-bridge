"""Prepare development tool updates from the repository root."""

from difflib import unified_diff
from pathlib import Path
import re
import subprocess
import sys
import tomllib


MISE = Path("mise.toml")
FIXTURE = Path("testdata/runtime-fixture/go.mod")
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


def rust_pin():
    builders = re.findall(
        rf"^FROM --platform=\$BUILDPLATFORM rust:({VERSION})-trixie@sha256:[0-9a-f]{{64}} AS builder$",
        Path("Dockerfile").read_text(), re.MULTILINE,
    )
    if len(builders) != 1:
        raise ValueError("Expected one exact digest-pinned Rust builder in Dockerfile")
    return builders[0]


def check():
    tools = tomllib.loads(MISE.read_text())["tools"]
    if tools["rust"]["version"] != rust_pin():
        raise ValueError("Dockerfile and mise.toml Rust versions differ; run tool_pins.py sync-rust")
    if re.findall(rf"^go ({VERSION})$", FIXTURE.read_text(), re.MULTILINE) != [tools["go"]]:
        raise ValueError("Runtime fixture and mise.toml Go versions differ")
    print(f"Pinned Rust builder: {tools['rust']['version']}; pinned Go fixture: {tools['go']}")


def sync_rust():
    target = rust_pin()
    mise = MISE.read_text()
    local = tomllib.loads(mise)["tools"]["rust"]["version"]
    if version(local) > version(target):
        raise ValueError(f"Builder Rust {target} is older than the local pin; review the Dockerfile update")
    if local != target:
        updated, count = re.subn(rf'^(rust = \{{ version = "){re.escape(local)}(",)',
                                 rf'\g<1>{target}\g<2>', mise, flags=re.MULTILINE)
        if count != 1:
            raise ValueError("Expected one exact Rust pin in mise.toml")
        MISE.write_text(updated)
    check()


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["patch"]:
            patch()
        elif sys.argv[1:] == ["check"]:
            check()
        elif sys.argv[1:] == ["sync-rust"]:
            sync_rust()
        else:
            sys.exit("usage: python3 scripts/tool_pins.py {patch|check|sync-rust}")
    except (KeyError, OSError, ValueError, subprocess.CalledProcessError) as exc:
        sys.exit(f"Tool pin update failed: {exc}")
