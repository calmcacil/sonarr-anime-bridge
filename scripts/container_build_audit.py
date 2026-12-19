"""Audit actual BuildKit inputs and compilation reuse in disposable storage."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile
import time
import uuid


from release_scope import runtime_path


ROOT = Path(__file__).resolve().parents[1]
RUSTC = re.compile(r"\brustc --crate-name \w+$", re.MULTILINE)


def inventory(directory):
    return {str(path.relative_to(directory)): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in directory.rglob("*") if path.is_file()}


def assert_cache(log, command, cached):
    match = re.search(rf"^(#\d+) \[builder .*\] RUN .*{re.escape(command)}", log, re.MULTILINE)
    if not match:
        raise AssertionError(f"Missing BuildKit step: {command}")
    hit = re.search(rf"^{match[1]} CACHED\s*$", log, re.MULTILINE) is not None
    if hit != cached:
        raise AssertionError(f"Expected {command} cached={cached}, observed {hit}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="Retain logs and measurements here")
    args = parser.parse_args()
    builder = "sab-audit-" + uuid.uuid4().hex[:12]
    image = builder + ":check"
    machine = platform.machine().lower()
    architecture = {"x86_64": "amd64", "aarch64": "arm64", "arm64": "arm64"}.get(machine)
    if architecture is None:
        raise SystemExit(f"Unsupported native architecture: {machine}")
    output = args.output or Path(tempfile.mkdtemp(prefix="sab-build-evidence-"))
    output.mkdir(parents=True, exist_ok=True)
    metrics = {"revision": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
               "architecture": architecture, "builder": builder, "builds": {}}

    def run(*command, label, error=None):
        start = time.monotonic()
        result = subprocess.run(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        (output / f"{label}.log").write_text(result.stdout)
        if (result.returncode != 0) != (error is not None) or (error and error not in result.stdout):
            print("\n".join(result.stdout.splitlines()[-80:]), flush=True)
            raise RuntimeError(f"{label}: unexpected exit {result.returncode}; see {output / (label + '.log')}")
        if label.startswith("build-"):
            metrics["builds"][label] = {"seconds": round(time.monotonic() - start, 3),
                                      "compile_invocations": len(RUSTC.findall(result.stdout))}
        print(f"{label}: exit={result.returncode}, seconds={time.monotonic() - start:.3f}", flush=True)
        return result.stdout

    try:
        run("docker", "buildx", "version", label="buildx-version")
        run("docker", "version", label="docker-version")
        run("docker", "buildx", "create", "--name", builder, "--driver", "docker-container", label="create")
        with tempfile.TemporaryDirectory(prefix="sab-audit-context-") as directory:
            scratch = Path(directory)
            context = scratch / "context"
            context.mkdir()
            # Include unstaged production inputs for local audits, but not unrelated untracked files.
            tracked = set(subprocess.check_output(["git", "ls-files", "-z"], cwd=ROOT).decode().split("\0"))
            untracked = subprocess.check_output(
                ["git", "ls-files", "--others", "--exclude-standard", "-z"], cwd=ROOT,
            ).decode().split("\0")
            for name in sorted(tracked | {name for name in untracked if runtime_path(name)}):
                source = ROOT / name
                if source.is_file() and not source.is_symlink():
                    target = context / name
                    target.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(source, target)
            sentinels = ["credentials.pem", ".env", "appdata/cache.db", ".local-baseline/profile.pprof",
                         "src/audit/private.key", "src/audit/artifact.bin", "target/debug/cache.db",
                         "tests/fixture.rs", "testdata/runtime-fixture/src/audit.rs"]
            for name in sentinels:
                target = context / name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text("harmless excluded sentinel\n")
            nested = context / "src/audit/nested/input.rs"
            nested.parent.mkdir(parents=True)
            nested.write_text("const AUDIT: () = ();\n")
            expected = {name: value for name, value in inventory(context).items() if runtime_path(name)}
            audit_recipe = scratch / "audit.Dockerfile"
            audit_recipe.write_text("FROM scratch\nCOPY . /\n")
            export = scratch / "export"
            run("docker", "buildx", "build", "--builder", builder, "--progress=plain", "-f", str(audit_recipe),
                "--output", f"type=local,dest={export}", str(context), label="context")
            actual = inventory(export)
            if actual != expected:
                raise AssertionError(f"Context mismatch: extra={actual.keys() - expected.keys()}, "
                                     f"missing={expected.keys() - actual.keys()}")
            metrics["context_bytes"] = sum((export / name).stat().st_size for name in actual)
            metrics["context_files"] = sorted(actual)
            # Instrument only this disposable recipe; the production flags/cache remain intact.
            recipe = context / "Dockerfile"
            # BuildKit clips verbose compiler output before the final crate. Keep
            # just invocation prefixes on success and compiler errors on failure.
            command = 'cargo build --locked --offline --release --target "$target"'
            instrumented = (
                'cargo build -vv --locked --offline --release --target "$target" 2>/tmp/cargo.log '
                '|| { grep -A10 "^error" /tmp/cargo.log; exit 1; }; '
                'grep -oE "rustc --crate-name [[:alnum:]_]+" /tmp/cargo.log || true'
            )
            recipe.write_text(recipe.read_text().replace(command, instrumented))

            def build(label, *, version="audit", expected=None, error=None):
                log = run("docker", "buildx", "build", "--builder", builder, "--progress=plain",
                          "--platform", f"linux/{architecture}", "--build-arg", f"VERSION={version}",
                          "--load", "--tag", image,
                          str(context), label="build-" + label, error=error)
                if error is None:
                    reported = subprocess.check_output(["docker", "run", "--rm", image, "--version"], text=True)
                    if reported != f"{expected or version}\n":
                        raise AssertionError(f"{label}: incorrect rebuilt version: {reported!r}")
                return log

            compile_command = "--mount=type=cache,id=rust-target"
            assert_cache(build("cold"), compile_command, False)
            assert_cache(build("warm"), compile_command, True)
            for name in sentinels:
                (context / name).write_text("changed harmless excluded sentinel\n")
            assert_cache(build("excluded-edit"), compile_command, True)
            assert_cache(build("version-edit", version="audit-version"), compile_command, False)

            source = context / "src/main.rs"
            original = source.read_text()
            option = 'option_env!("BRIDGE_VERSION")'
            if original.count(option) != 1:
                raise AssertionError("Could not identify Rust version injection for the source edit")
            source.write_text(original.replace(option, 'Some("audit-edited")'))
            assert_cache(build("source-edit", expected="audit-edited"), compile_command, False)
            cold = metrics["builds"]["build-cold"]["compile_invocations"]
            edited = metrics["builds"]["build-source-edit"]["compile_invocations"]
            if not 0 < edited < cold:
                raise AssertionError(f"Compilation reuse missing: cold={cold}, edit={edited}")

            manifest = context / "Cargo.toml"
            manifest.write_text(manifest.read_text() + "\n# build audit dependency input\n")
            module_log = build("manifest-edit", expected="audit-edited")
            assert_cache(module_log, compile_command, False)
            assert_cache(module_log, "cargo fetch --locked", False)
            source.write_text(original + '\ncompile_error!("build audit intentional compile error");\n')
            build("compile-failure", error="error: build audit intentional compile error")
            manifest.write_text("not a Cargo manifest\n")
            build("manifest-failure", error="error: key with no value, expected `=`")
    finally:
        subprocess.run(["docker", "image", "rm", image], check=False, capture_output=True)
        subprocess.run(["docker", "buildx", "rm", builder], check=False)
        (output / "measurements.json").write_text(json.dumps(metrics, indent=2) + "\n")
        print(json.dumps(metrics, indent=2), flush=True)
        print(f"Build audit evidence: {output}", flush=True)
        summary = os.environ.get("GITHUB_STEP_SUMMARY")
        if summary:
            with open(summary, "a") as stream:
                stream.write("\n### Disposable build audit\n```json\n" + json.dumps(metrics, indent=2) + "\n```\n")


if __name__ == "__main__":
    main()
