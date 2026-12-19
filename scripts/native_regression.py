#!/usr/bin/env python3
"""Compare native release/work binaries against reproducible input snapshots."""

import argparse
from contextlib import closing, nullcontext
from datetime import datetime, timezone
import difflib
import fcntl
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from http.client import HTTPException, IncompleteRead
import io
import json
import math
import os
from pathlib import Path
import platform
import re
import secrets
import shutil
import signal
import socket
import sqlite3
import statistics
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
from urllib.error import HTTPError, URLError
from urllib.request import build_opener, HTTPRedirectHandler, ProxyHandler, Request
import zipfile


ROOT = Path(__file__).resolve().parents[1]
UPSTREAM = "calmcacil/sonarr-anime-bridge"
STABLE_TAG = re.compile(r"v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)")
MAPPING_URL = "https://github.com/anibridge/anibridge-mappings/releases/download/v3/mappings.json.zst"
SEASONS = ("ALL", "WINTER", "SPRING", "SUMMER", "FALL")
CATEGORIES = ("series", "series-new")
COUNTRY_CASES = (("unrestricted", "", None), ("default-restricted", "JP", None),
                 ("explicit-csv", "JP", "CN,KR"), ("all-override", "JP", "ALL"))
TOKEN = secrets.token_hex(24)


class NoRedirects(HTTPRedirectHandler):
    def redirect_request(self, *_):
        return None


HTTP = build_opener(ProxyHandler({}), NoRedirects())


def stable_tag(value):
    if not STABLE_TAG.fullmatch(value):
        raise ValueError(f"Expected a stable release tag such as v2.15.2, got {value!r}")
    return value


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def command(args, *, cwd=ROOT, timeout=360, env=None):
    result = subprocess.run(args, cwd=cwd, env=env, timeout=timeout,
                            capture_output=True, text=True, check=False)
    if result.returncode:
        raise RuntimeError(f"Command failed: {' '.join(map(str, args))}\n{result.stderr or result.stdout}")
    return result.stdout.strip()


def file_sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def binary_info(path):
    path = path.resolve(strict=True)
    if not path.is_file() or not os.access(path, os.X_OK):
        raise ValueError(f"Binary is not executable: {path}")
    return {"path": str(path), "sha256": file_sha256(path),
            "version": command([str(path), "--version"], timeout=10)}


def rust_toolchain(source):
    return command(["rustc", "-vV"], cwd=source) + "\n" + command(["cargo", "--version"], cwd=source)


def build_binary(source, binary, version, rust, timeout):
    if rust:
        target = source / "target"
        env = dict(os.environ, BRIDGE_VERSION=version, CARGO_TARGET_DIR=str(target))
        env.pop("CARGO_BUILD_TARGET", None)
        command(["cargo", "build", "--locked", "--release"], cwd=source, timeout=timeout, env=env)
        shutil.copy2(target / "release" / "server", binary)
    else:
        command(["go", "build", "-buildvcs=false", "-trimpath", "-ldflags=-s -w -X main.version=" + version,
                 "-o", str(binary), "./cmd/server"], cwd=source, timeout=timeout)


def latest_go_release(output, timeout):
    pages = json.loads(command(["gh", "api", "--hostname", "github.com", "--paginate", "--slurp",
                                f"repos/{UPSTREAM}/releases?per_page=100"], timeout=timeout))
    tags = {release["tag_name"] for page in pages for release in page
            if not release["draft"] and not release["prerelease"] and release["published_at"]
            and STABLE_TAG.fullmatch(release["tag_name"])}
    if not tags:
        raise ValueError("No published stable release tags found")
    remote = f"https://github.com/{UPSTREAM}.git"
    refs = dict(line.split()[::-1] for line in command(["git", "ls-remote", "--tags", remote],
                                                       timeout=timeout).splitlines())
    for tag in sorted(tags, key=lambda value: tuple(map(int, value[1:].split("."))), reverse=True):
        ref = f"refs/tags/{tag}"
        commit = refs.get(ref + "^{}") or refs.get(ref)
        if not commit:
            raise ValueError(f"Published release {tag} has no upstream tag")
        source_repo = ROOT
        try:
            command(["git", "cat-file", "-e", f"{commit}^{{commit}}"])
        except RuntimeError:
            source_repo = output / "release-source.git"
            if not source_repo.exists():
                command(["git", "init", "--bare", str(source_repo)])
            command(["git", "fetch", "--depth=1", remote, ref], cwd=source_repo, timeout=timeout)
            if command(["git", "rev-parse", "FETCH_HEAD^{commit}"], cwd=source_repo) != commit:
                raise ValueError(f"Upstream tag {tag} changed during resolution; rerun the comparison")
        files = command(["git", "ls-tree", "-r", "--name-only", commit, "--",
                         "Cargo.toml", "go.mod", "cmd/server/main.go"], cwd=source_repo).splitlines()
        if "Cargo.toml" not in files and {"go.mod", "cmd/server/main.go"} <= set(files):
            return tag, commit, source_repo
    raise ValueError("No published stable Go release found")


def extract_source(repo, commit, destination, timeout):
    archive = subprocess.run(["git", "archive", commit], cwd=repo, capture_output=True,
                             check=True, timeout=timeout).stdout
    with tarfile.open(fileobj=io.BytesIO(archive)) as entries:
        entries.extractall(destination, filter="data")


def release_binary(args, output):
    if args.ref_binary:
        info = binary_info(args.ref_binary)
        version_tag = "v" + info["version"].removeprefix("v")
        tag = args.ref_tag or (version_tag if STABLE_TAG.fullmatch(version_tag) else None)
        if tag and info["version"] not in (tag, tag[1:]):
            raise ValueError(f"Reference binary reports {info['version']!r}, expected {tag}")
        return Path(info["path"]), dict(info, tag=tag, commit=getattr(args, "ref_commit", None),
                                       source="supplied binary")
    tag = args.ref_tag
    latest_go = tag is None
    if latest_go:
        tag, commit, source_repo = latest_go_release(output, args.timeout)
        source_ref = commit
    else:
        stable_tag(tag)
        source_repo, source_ref = ROOT, f"refs/tags/{tag}"
        try:
            commit = command(["git", "rev-parse", "--verify", f"{source_ref}^{{commit}}"])
        except RuntimeError:
            source_repo = output / "release-source.git"
            remote = command(["git", "remote", "get-url", "origin"])
            command(["git", "init", "--bare", str(source_repo)])
            command(["git", "fetch", "--depth=1", remote, source_ref], cwd=source_repo, timeout=args.timeout)
            source_ref = "FETCH_HEAD"
            commit = command(["git", "rev-parse", f"{source_ref}^{{commit}}"], cwd=source_repo)
    archive = subprocess.run(["git", "archive", source_ref], cwd=source_repo,
                             capture_output=True, check=True, timeout=args.timeout).stdout
    source = output / "release-source"
    with tarfile.open(fileobj=io.BytesIO(archive)) as entries:
        rust = "Cargo.toml" in entries.getnames()
        if rust:
            source.mkdir()
            entries.extractall(source, filter="data")
    if rust:
        toolchain = rust_toolchain(source)
        target = {key: os.environ.get(key) for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS")}
        cache_key = f"{commit}\n{tag}\n{toolchain}\n{target}\nlocked-release-v1"
    else:
        toolchain = command(["go", "version"])
        target = command(["go", "env", "GOOS", "GOARCH", "GOEXPERIMENT", "CGO_ENABLED", "GOFLAGS"])
        cache_key = f"{commit}\n{toolchain}\n{target}\ntrimpath-s-w-v1"
    if not latest_go:
        cache = args.cache_dir.resolve() / sha256(cache_key.encode())
        cache.mkdir(parents=True, exist_ok=True)
        binary, metadata = cache / "server", cache / "binary.json"
        if binary.exists() and metadata.exists():
            try:
                info = binary_info(binary)
                saved = json.loads(metadata.read_text())
                if (info["sha256"], info["version"], saved.get("tag"), saved.get("commit")) == (
                        saved.get("sha256"), tag, tag, commit):
                    return binary, dict(info, tag=tag, commit=commit, toolchain=toolchain,
                                        build="rust" if rust else "go", source="cached tag build")
            except (OSError, ValueError, RuntimeError, AttributeError):
                pass
    if not rust:
        source.mkdir()
        with tarfile.open(fileobj=io.BytesIO(archive)) as entries:
            entries.extractall(source, filter="data")
    built = output / "released.bin"
    build_binary(source, built, tag, rust, args.timeout)
    info = binary_info(built)
    if info["version"] != tag:
        raise ValueError(f"Built reference reports {info['version']!r}, expected {tag}")
    if not latest_go:
        temporary = cache / f"server-{os.getpid()}"
        shutil.copy2(built, temporary)
        temporary.replace(binary)
        # A racing cache writer can at worst cause a later verified cache rebuild.
        write_json(metadata, {"sha256": info["sha256"], "commit": commit, "tag": tag})
    return built, dict(info, tag=tag, commit=commit, toolchain=toolchain, latest_stable_go=latest_go,
                       build="rust" if rust else "go", source="tag build")


def work_binary(args, output):
    if args.work_binary:
        info = binary_info(args.work_binary)
        version = getattr(args, "work_version", None)
        if version and info["version"] != version:
            raise ValueError(f"Working binary reports {info['version']!r}, expected {version!r}")
        return Path(info["path"]), dict(info, commit=getattr(args, "work_commit", None), source="supplied binary")
    commit = command(["git", "rev-parse", "HEAD"])
    dirty = bool(command(["git", "status", "--porcelain"]))
    binary = output / "working.bin"
    version = getattr(args, "work_version", None) or "work-" + commit[:12] + ("-dirty" if dirty else "")
    rust = (ROOT / "Cargo.toml").is_file()
    if rust and not dirty:
        with tempfile.TemporaryDirectory(prefix="sab-rust-source-") as folder:
            source = Path(folder)
            extract_source(ROOT, commit, source, args.timeout)
            toolchain = rust_toolchain(source)
            build_binary(source, binary, version, True, args.timeout)
    else:
        toolchain = rust_toolchain(ROOT) if rust else command(["go", "version"])
        build_binary(ROOT, binary, version, rust, args.timeout)
    info = binary_info(binary)
    if info["version"] != version:
        raise ValueError(f"Built candidate reports {info['version']!r}, expected {version!r}")
    return binary, dict(info, commit=commit, dirty=dirty, toolchain=toolchain,
                        build="rust" if rust else "go", source="working checkout" if dirty or not rust else "commit build")


def parse_shows(raw, *, nonempty=False):
    rows = json.loads(raw)
    if not isinstance(rows, list) or (nonempty and not rows):
        raise ValueError("Expected a nonempty show array" if nonempty else "Expected a show array")
    for row in rows:
        if not isinstance(row, dict) or type(row.get("id")) is not int or row["id"] <= 0:
            raise ValueError("Invalid show record in year snapshot")
    return rows


def december(rows, year):
    return [row for row in rows if isinstance(row.get("startDate"), dict)
            and row["startDate"].get("year") == year and row["startDate"].get("month") == 12]


def save_snapshot(path, year, full, prior, mapping, reference, *, captured_at=None):
    full_rows = parse_shows(full, nonempty=True)
    prior_rows = december(parse_shows(prior), year-1)
    path.mkdir()
    payloads = {f"{year}.json": full, f"{year-1}.json": json.dumps(prior_rows).encode(),
                "mappings.json.zst": mapping}
    manifest = {"version": 1, "year": year, "captured_at": captured_at or datetime.now(timezone.utc).isoformat(),
                "reference": reference, "counts": {str(year): len(full_rows), str(year-1): len(prior_rows)},
                "files": {}}
    for name, raw in payloads.items():
        (path / name).write_bytes(raw)
        manifest["files"][name] = {"sha256": sha256(raw), "bytes": len(raw)}
    write_json(path / "manifest.json", manifest)
    return load_snapshot(path, year)


def load_snapshot(path, year):
    manifest = json.loads((path / "manifest.json").read_text())
    names = {f"{year}.json", f"{year-1}.json", "mappings.json.zst"}
    if (not isinstance(manifest, dict) or manifest.get("version") != 1 or manifest.get("year") != year
            or not isinstance(manifest.get("files"), dict) or set(manifest["files"]) != names):
        raise ValueError("Snapshot version, year, or file list does not match this run")
    payloads = {}
    for name in sorted(names):
        raw = (path / name).read_bytes()
        metadata = manifest["files"][name]
        if (not isinstance(metadata, dict) or sha256(raw) != metadata.get("sha256")
                or len(raw) != metadata.get("bytes")):
            raise ValueError(f"Snapshot checksum/size mismatch: {name}")
        payloads[name] = raw
    full = parse_shows(payloads[f"{year}.json"], nonempty=True)
    prior = parse_shows(payloads[f"{year-1}.json"])
    if prior != december(prior, year-1):
        raise ValueError("Prior-year snapshot must contain only preceding December starts")
    if manifest.get("counts") != {str(year): len(full), str(year-1): len(prior)}:
        raise ValueError("Snapshot counts do not match captured records")
    if not payloads["mappings.json.zst"]:
        raise ValueError("Snapshot mapping is empty")
    return manifest, payloads


def seed_years(data, years, *, now=None):
    data.mkdir()
    with closing(sqlite3.connect(data / "cache.db")) as db:
        db.execute("CREATE TABLE year_cache (year INTEGER PRIMARY KEY, data BLOB NOT NULL, fetched_at INTEGER NOT NULL, last_hit INTEGER NOT NULL DEFAULT 0)")
        if now is None:
            now = int(time.time())
        db.executemany("INSERT INTO year_cache VALUES (?, ?, ?, ?)",
                       [(year, raw, now, now) for year, raw in years.items()])
        db.commit()


def seed_mapping(data, mapping, mapping_url):
    (data / "mappings.json.zst").write_bytes(mapping)
    write_json(data / "mappings.json.zst.meta.json", {"url": mapping_url, "etag": '"snapshot"'})


def seed_data(data, year, payloads, mapping_url, *, now=None):
    seed_years(data, {y: payloads[f"{y}.json"] for y in (year, year-1)}, now=now)
    seed_mapping(data, payloads["mappings.json.zst"], mapping_url)


def cached_years(data, year):
    if not (data / "cache.db").exists():
        return None
    try:
        with closing(sqlite3.connect(data / "cache.db", timeout=1)) as db:
            rows = dict(db.execute("SELECT year, data FROM year_cache WHERE year IN (?, ?)", (year, year-1)))
        if set(rows) != {year, year-1}:
            return None
        parse_shows(rows[year], nonempty=True)
        parse_shows(rows[year-1])
        return rows
    except sqlite3.OperationalError:
        return None


class MappingReplay:
    def __init__(self, payload):
        class Handler(BaseHTTPRequestHandler):
            def do_HEAD(self):
                if self.path != "/mappings.json.zst":
                    self.send_error(404)
                    return
                self.send_response(200)
                self.send_header("ETag", '"snapshot"')
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()

            def do_GET(self):
                self.do_HEAD()
                if self.path == "/mappings.json.zst":
                    self.wfile.write(payload)

            def log_message(self, *_):
                pass
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.url = f"http://127.0.0.1:{self.server.server_port}/mappings.json.zst"

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=2)


class Server:
    def __init__(self, binary, data, year, mapping_url, log, *, default_countries="", replay_proxy=None):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        self.base = f"http://127.0.0.1:{port}"
        self.data, self.log = data, log
        env = dict(os.environ, PORT=str(port), CACHE_DB_PATH=str(data / "cache.db"),
                   MAPPING_PATH=str(data / "mappings.json.zst"), MAPPING_URL=mapping_url,
                   PREWARM_YEARS=f"{year},{year-1}", INCLUDE_TYPES="TV,ONA", EXCLUDE_TAGS="",
                   FILTER_FUTURE_ENABLED="true", DEBUG_ENDPOINTS_ENABLED="true", ADMIN_TOKEN=TOKEN,
                   LOG_LEVEL="info", ALLOW_INSECURE_MAPPING_URL="1" if mapping_url.startswith("http:") else "0",
                   NO_PROXY="127.0.0.1,localhost,::1", no_proxy="127.0.0.1,localhost,::1")
        env.update(DEFAULT_COUNTRIES=default_countries, TZ="UTC")
        if replay_proxy:
            for proxy in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"):
                env[proxy] = replay_proxy
        with log.open("wb") as stream:
            self.process = subprocess.Popen([str(binary)], env=env, stdout=stream, stderr=subprocess.STDOUT)

    def exchange(self, path, *, method="GET", auth=True, timeout=10):
        if self.process.poll() is not None:
            raise RuntimeError(f"Server exited with {self.process.returncode}; see {self.log}")
        headers = {"Authorization": f"Bearer {TOKEN}"} if auth else {}
        req = Request(self.base + path, method=method, headers=headers)
        try:
            response = HTTP.open(req, timeout=timeout)
        except HTTPError as error:
            response = error
        with response:
            try:
                body = response.read()
            except IncompleteRead as error:
                return error.partial, response.headers, response.status, str(error)
            return body, response.headers, response.status, None

    def request(self, path, *, method="GET", status=200, auth=True, timeout=10):
        body, headers, actual, error = self.exchange(path, method=method, auth=auth, timeout=timeout)
        if error:
            raise RuntimeError(f"{method} {path}: {error}")
        if actual != status:
            raise RuntimeError(f"{method} {path}: HTTP {actual}, expected {status}: {body[:300]!r}")
        return body, headers

    def ready(self, year, timeout):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                raise RuntimeError(f"Server exited before readiness; see {self.log}")
            try:
                raw, _ = self.request("/health", timeout=min(2, max(.1, deadline-time.monotonic())))
                health = json.loads(raw)
                if (health["status"] == "ok" and health["checks"]["cache"]["status"] == "ok"
                        and health["checks"]["resolver"]["status"] == "ok" and cached_years(self.data, year)):
                    return health
            except (URLError, TimeoutError, RuntimeError):
                pass
            time.sleep(.1)
        raise TimeoutError(f"Readiness timed out after {timeout}s; see {self.log}")

    def stop(self):
        if self.process.poll() is not None:
            raise RuntimeError(f"Server exited before shutdown ({self.process.returncode}); see {self.log}")
        self.process.terminate()
        try:
            self.process.wait(timeout=20)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(timeout=5)
            raise TimeoutError(f"Shutdown exceeded 20s; see {self.log}")
        if self.process.returncode != 0:
            raise RuntimeError(f"Server shutdown failed ({self.process.returncode}); see {self.log}")

    def cleanup(self):
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=20)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=5)


def capture(args, binary, output, reference, owned, year, *, previous=None):
    mapping_replay = MappingReplay(previous["mappings.json.zst"]) if previous else nullcontext()
    with tempfile.TemporaryDirectory(prefix="sab-capture-") as runtime, mapping_replay as mapping:
        data = Path(runtime) / "data"
        if previous:
            seed_years(data, {year-1: previous[f"{year-1}.json"]})
            seed_mapping(data, previous["mappings.json.zst"], mapping.url)
        else:
            data.mkdir()
        server = Server(binary, data, year, mapping.url if mapping else MAPPING_URL, output / "capture.log")
        owned.append(server)
        try:
            server.ready(year, args.timeout)
            server.stop()
            rows = cached_years(data, year)
            if rows is None:
                raise ValueError("Capture did not persist both valid year arrays")
            mapping_bytes = (data / "mappings.json.zst").read_bytes()
            if previous and (rows[year-1], mapping_bytes) != (previous[f"{year-1}.json"], previous["mappings.json.zst"]):
                raise ValueError("Capture changed the frozen older full year or mappings")
            return save_snapshot(output / "snapshot", year, rows[year], rows[year-1], mapping_bytes, reference)
        finally:
            server.cleanup()


def cached_inputs(args, released, output, reference, owned, year, *, previous=None):
    home = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    cache = (home / "sonarr-anime-bridge/native-regression/v1").resolve()
    if not home.is_absolute() or cache.is_relative_to(ROOT):
        raise ValueError("Native snapshot cache must be an absolute path outside the checkout")
    cache.mkdir(parents=True, exist_ok=True)
    archive = cache / f"{year}.zip"
    with archive.with_suffix(".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if archive.exists():
            try:
                with zipfile.ZipFile(archive) as saved:
                    manifest, payloads = load_snapshot(zipfile.Path(saved), year)
                captured = datetime.fromisoformat(manifest["captured_at"])
                age = datetime.now(timezone.utc) - captured
                if 0 <= age.days < 30:
                    print(f"Reusing native snapshot: {archive}", flush=True)
                    return manifest, payloads
            except (ValueError, TypeError, KeyError, FileNotFoundError, zipfile.BadZipFile) as error:
                print(f"Invalid snapshot {archive}: {error}", file=sys.stderr)
        print(f"Capturing native snapshot: {archive}", flush=True)
        manifest, payloads = capture(args, released, output, reference, owned, year, previous=previous)
        if not reference.get("latest_stable_go"):
            return manifest, payloads
        with tempfile.TemporaryDirectory(dir=cache) as staging:
            temporary = Path(staging) / archive.name
            with zipfile.ZipFile(temporary, "w") as saved:
                saved.writestr("manifest.json", json.dumps(manifest))
                for name, raw in payloads.items():
                    saved.writestr(name, raw)
            temporary.replace(archive)
        return manifest, payloads


def response_array(raw, nonempty=False):
    rows = json.loads(raw)
    check_response_rows(rows, nonempty)
    return rows


def check_response_rows(rows, nonempty=False, *, require_title=False):
    if not isinstance(rows, list) or (nonempty and not rows):
        raise ValueError("Expected nonempty ALL/series result" if nonempty else "List response is not an array")
    for row in rows:
        if (not isinstance(row, dict) or type(row.get("tvdbId")) is not int or row["tvdbId"] <= 0
                or not isinstance(row.get("title"), str) or (require_title and not row["title"])):
            raise ValueError("Malformed list response record")


def list_path(year, season, category="series", country=None):
    path = f"/list?year={year}&season={season}&category={category}"
    return path if country is None else path + f"&country={country}"


def matrix(server, output, label, year):
    results = {}
    for season in SEASONS:
        for category in CATEGORIES:
            raw, _ = server.request(list_path(year, season, category))
            (output / f"{label}-{season}-{category}.json").write_bytes(raw)
            results[f"{season}/{category}"] = raw
    return results


def parse_matrix(results):
    return {key: response_array(raw, nonempty=key == "ALL/series") for key, raw in results.items()}


def compare(expected, actual, output, label):
    if expected == actual:
        return
    before = json.dumps(expected, indent=2, sort_keys=True).splitlines(keepends=True)
    after = json.dumps(actual, indent=2, sort_keys=True).splitlines(keepends=True)
    diff = "".join(difflib.unified_diff(before, after, fromfile="released", tofile=label))
    (output / f"{label}.diff").write_text(diff)
    raise ValueError(f"Ordered response mismatch; see {output / (label + '.diff')}")


def endpoints(server, year):
    for path in ("/list?season=INVALID", "/list?year=abc", "/list?category=invalid"):
        server.request(path, status=400)
    for path, allow in (("/list", "GET, HEAD"), ("/cache/clear", "POST")):
        _, headers = server.request(path, method="POST" if path == "/list" else "GET", status=405)
        if headers.get("Allow") != allow:
            raise ValueError(f"Incorrect Allow header for {path}")
    for path in ("/cache/stats", "/cache/clear"):
        server.request(path, method="POST" if path.endswith("clear") else "GET", status=404, auth=False)
    for path in ("/health", list_path(year, "ALL")):
        raw, _ = server.request(path, method="HEAD")
        if raw:
            raise ValueError(f"HEAD {path} unexpectedly returned a body")


def measure(servers, expected, year, samples, *, raw_expected=False):
    timings = {name: {} for name in servers}
    for season in ("SUMMER", "WINTER", "ALL"):
        values = {name: [] for name in servers}
        size = {}
        for index in range(samples):
            order = tuple(servers) if index % 2 == 0 else tuple(reversed(servers))
            for name in order:
                started = time.perf_counter()
                raw, _ = servers[name].request(list_path(year, season))
                values[name].append((time.perf_counter() - started) * 1000)
                baseline = expected[name] if raw_expected else expected
                if (raw if raw_expected else response_array(raw)) != baseline[f"{season}/series"]:
                    raise ValueError(f"Response changed during {name} {season} timing")
                size[name] = len(raw)
        if samples:
            for name in servers:
                ordered = sorted(values[name])
                timings[name][season] = {"samples": samples, "median_ms": statistics.median(ordered),
                                         "p95_ms": ordered[math.ceil(samples*.95)-1],
                                         "response_bytes": size[name]}
                if not raw_expected:
                    timings[name][season]["shows"] = len(expected[f"{season}/series"])
    return timings


def log_events(log):
    with log.open() as stream:
        for line_number, line in enumerate(stream, 1):
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                continue
            if isinstance(event, dict):
                yield line_number, event


def assert_no_fetch(log):
    for _, event in log_events(log):
        if event.get("task") == "year_fetch" and event.get("outcome") == "started":
            raise ValueError(f"Replay unexpectedly fetched upstream year data; see {log}")


def start_replay(binary, name, year, payloads, mapping_url, log, report, owned, *, countries="", now=None,
                 data=None):
    if data is None:
        data = Path(tempfile.mkdtemp(prefix=f"sab-{name}-"))
        report.setdefault("runtime_directories", []).append(str(data))
        data.rmdir()
        seed_data(data, year, payloads, mapping_url, now=now)
    proxy = mapping_url.rsplit("/", 1)[0]
    server = Server(binary, data, year, mapping_url, log, default_countries=countries, replay_proxy=proxy)
    owned.append(server)
    return server


def clear_cache(server):
    body, _ = server.request("/cache/clear", method="POST")
    if json.loads(body).get("status") != "ok":
        raise ValueError(f"Cache clear failed; see {server.log}")
    body, _ = server.request("/cache/stats")
    if json.loads(body).get("entries") != 0:
        raise ValueError(f"Cache clear left rows; see {server.log}")


def retain_snapshot(path, manifest, payloads):
    if not path.exists():
        path.mkdir()
        write_json(path / "manifest.json", manifest)
        for name, raw in payloads.items():
            (path / name).write_bytes(raw)


def handoff_windows(args, output, released, reference, owned):
    year = args.year
    if args.snapshot:
        previous = load_snapshot(args.prior_snapshot.resolve(), year-1)
        current = load_snapshot(args.snapshot.resolve(), year)
    else:
        previous = cached_inputs(args, released, output, reference, owned, year-1)
        older_manifest, older_payloads = previous
        capture_output = output / "newer-capture"
        capture_output.mkdir()
        manifest, payloads = cached_inputs(args, released, capture_output, reference, owned, year,
                                           previous=older_payloads)
        newer = output / str(year)
        newer.mkdir()
        current = save_snapshot(newer / "snapshot", year, payloads[f"{year}.json"],
                                older_payloads[f"{year-1}.json"], older_payloads["mappings.json.zst"],
                                {"full": manifest, "overflow_and_mapping": older_manifest},
                                captured_at=manifest["captured_at"])
    _, older = previous
    _, newer = current
    if older["mappings.json.zst"] != newer["mappings.json.zst"]:
        raise ValueError("Handoff snapshots must contain identical mapping bytes")
    overlap = f"{year-1}.json"
    expected = december(parse_shows(older[overlap]), year-1)
    if json.dumps(expected, sort_keys=True) != json.dumps(parse_shows(newer[overlap]), sort_keys=True):
        raise ValueError("Newer snapshot overflow must match December of the frozen older full year in order")
    return {year-1: previous, year: current}


REPLAY_ERRORS = (OSError, RuntimeError, ValueError, KeyError, TypeError, HTTPException, subprocess.SubprocessError)


def record_check(checks, key, check, *args):
    try:
        result = check(*args)
    except REPLAY_ERRORS as error:
        checks[key] = {"error": str(error)}
        return False
    checks[key] = True if result is None else result
    return True


def check_frozen_data(server, year, payloads):
    if cached_years(server.data, year) != {y: payloads[f"{y}.json"] for y in (year, year-1)}:
        raise ValueError("Replay year rows changed")
    if (server.data / "mappings.json.zst").read_bytes() != payloads["mappings.json.zst"]:
        raise ValueError("Replay mapping bytes changed")


def capture_case(server, path, body_path, timeout):
    if server is None:
        return {"error": "Server did not reach readiness"}
    try:
        raw, headers, status, error = server.exchange(path, timeout=timeout)
    except REPLAY_ERRORS as error:
        return {"error": str(error)}
    body_path.write_bytes(raw)
    result = {"body": body_path.name, "status": status, "bytes": len(raw), "sha256": sha256(raw),
              "content_type": headers.get("Content-Type")}
    if error is not None:
        result["error"] = error
    elif status != 200:
        result["error"] = f"HTTP {status}, expected 200"
    elif result["content_type"] != "application/json":
        result["error"] = f"Unexpected Content-Type: {result['content_type']!r}"
    return result


def capture_window(args, root, year, payloads, mapping_url, binaries, now, report, owned):
    cases = {}
    for countries in ("", "JP"):
        group = "restricted" if countries else "unrestricted"
        variants = [(variant, country) for variant, default, country in COUNTRY_CASES if default == countries]
        previous = {}
        for stage in ("initial", "restart"):
            servers, ready, stage_cases = {}, {}, []
            checks = report["runtime_checks"].setdefault(f"{year}/{group}/{stage}", {})
            for name, binary in binaries.items():
                result = checks[name] = {}
                log = root / f"{group}-{stage}-{name}.log"
                if stage == "restart" and name not in previous:
                    result["error"] = "Initial process did not shut down successfully"
                    continue
                try:
                    server = start_replay(binary, name, year, payloads, mapping_url, log, report, owned,
                                          countries=countries, now=now, data=previous.get(name))
                except REPLAY_ERRORS as error:
                    result["error"] = str(error)
                    continue
                servers[name] = server
                if record_check(result, "health", server.ready, year, min(args.timeout, 30)):
                    ready[name] = server
            for variant, country in variants:
                for season in SEASONS:
                    for category in CATEGORIES:
                        path = list_path(year, season, category, country)
                        folder = root / variant / stage / f"{season}-{category}"
                        folder.mkdir(parents=True)
                        case = {"year": year, "variant": variant, "stage": stage, "query": path,
                                "default_countries": countries, "season": season, "category": category,
                                "sides": {name: capture_case(ready.get(name), path, folder / f"{name}.body",
                                                             min(args.timeout, 10)) for name in binaries}}
                        write_json(folder / "case.json", case)
                        stage_cases.append(case)
                        cases[variant, stage, season, category] = (folder, case)
            if not countries and stage == "initial" and args.requests and len(ready) == len(binaries):
                def timings():
                    expected = {name: {f"{season}/series": (cases["unrestricted", stage, season, "series"][0]
                                                           / f"{name}.body").read_bytes() for season in SEASONS}
                                for name in ready}
                    return measure(ready, expected, year, args.requests, raw_expected=True)
                record_check(checks, "warm_http_timings", timings)
            for name, server in servers.items():
                result = checks[name]
                if name in ready:
                    record_check(result, "endpoints", endpoints, server, year)
                    record_check(result, "frozen_data", check_frozen_data, server, year, payloads)
                    if stage == "restart":
                        record_check(result, "clear", clear_cache, server)
                if record_check(result, "shutdown", server.stop) and stage == "initial":
                    previous[name] = server.data
                record_check(result, "no_upstream_year_start", assert_no_fetch, server.log)
                # The matrix submits one request at a time and precedes all other GET /list probes.
                events = ((line, event) for line, event in log_events(server.log)
                          if (event.get("task"), event.get("route"), event.get("method")) == ("request", "/list", "GET"))
                for case in stage_cases:
                    side = case["sides"][name]
                    if "status" not in side:
                        continue
                    evidence = next(events, None)
                    if evidence is not None:
                        line, event = evidence
                        side["request_log"] = {"file": f"{year}/{server.log.name}", "line": line, "event": event}
    return cases


def validate_case(folder, case):
    from native_regression_diff import decode_records

    rows = {}
    for name, side in case["sides"].items():
        errors = side.setdefault("errors", [])
        if "error" in side:
            errors.append(side["error"])
        if "body" not in side or side["status"] != 200:
            continue
        try:
            records = decode_records((folder / side["body"]).read_bytes())
            if isinstance(records, list):
                rows[name] = records
                side["count"] = len(records)
            nonempty = (case["season"], case["category"]) == ("ALL", "series") and case["variant"] in (
                "unrestricted", "all-override")
            check_response_rows(records, nonempty, require_title=True)
        except (ValueError, RecursionError) as error:
            errors.append(str(error))
        event = side.get("request_log", {}).get("event", {})
        if (type(event.get("result_count")) is not int or
                (event.get("status"), event.get("outcome"), event.get("cache_state"), event.get("year"),
                 event.get("season"), event.get("category"), event.get("result_count")) != (
                    200, "succeeded", "hit", case["year"], case["season"], case["category"], side.get("count"))):
            errors.append("Missing or nonmatching non-degraded list completion log")
    return rows


def compare_window(cases, payloads, year):
    from native_regression_diff import SourceRecords, differences

    sources = SourceRecords(year, payloads)
    initial = {}
    summary = {"paired_cases": len(cases), "passed_cases": 0, "failures": []}
    for (variant, stage, season, category), (folder, case) in cases.items():
        rows = validate_case(folder, case)
        key = (variant, season, category)
        comparisons = []
        if len(rows) == 2:
            comparisons.append(("released_vs_working", rows["released"], rows["working"]))
        if stage == "initial":
            initial[key] = rows
        else:
            for name in sorted(rows.keys() & initial[key].keys()):
                comparisons.append((f"{name}_before_vs_after", initial[key][name], rows[name]))
        case["comparisons"] = {label: differences(before, after, sources, season)
                               for label, before, after in comparisons}
        if sources.error and any(case["comparisons"].values()):
            case["source_lookup_error"] = sources.error
        passed = (not any(side["errors"] for side in case["sides"].values())
                  and len(comparisons) == (1 if stage == "initial" else 3)
                  and not any(case["comparisons"].values()))
        case["status"] = "passed" if passed else "failed"
        write_json(folder / "case.json", case)
        if passed:
            summary["passed_cases"] += 1
        else:
            summary["failures"].append(f"{year}/{variant}/{stage}/{season}-{category}/case.json")
    if sources.error:
        summary["source_lookup_error"] = sources.error
    return summary


def handoff(args, output, report, owned, binaries):
    started = time.monotonic()
    now = int(time.time())
    report["mode"] = "two-year handoff"
    report["settings"] = {"time_zone": "UTC", "cache_seeded_at": now, "INCLUDE_TYPES": "TV,ONA",
                          "EXCLUDE_TAGS": "", "FILTER_FUTURE_ENABLED": True, "DEBUG_ENDPOINTS_ENABLED": True,
                          "LOG_LEVEL": "info", "requests": args.requests}
    windows = handoff_windows(args, output, binaries["released"], report["released"], owned)
    report["snapshots"] = {}
    for year, (manifest, payloads) in windows.items():
        root = output / str(year)
        root.mkdir(exist_ok=True)
        retain_snapshot(root / "snapshot", manifest, payloads)
        report["snapshots"][str(year)] = manifest
    reference = report["released"]["tag"] or report["released"]["version"]
    print(f"Reference: {reference}; handoff years: {', '.join(map(str, windows))}", flush=True)
    report["phase_seconds"]["inputs"] = time.monotonic() - started
    started = time.monotonic()
    report["runtime_checks"] = {}
    with MappingReplay(windows[args.year][1]["mappings.json.zst"]) as mapping:
        cases = {year: capture_window(args, output / str(year), year, payloads, mapping.url, binaries, now, report, owned)
                 for year, (_, payloads) in windows.items()}
    report["matrix"] = {str(year): compare_window(cases[year], payloads, year)
                        for year, (_, payloads) in windows.items()}
    report["phase_seconds"]["comparison"] = time.monotonic() - started
    passed = sum(summary["passed_cases"] for summary in report["matrix"].values())
    runtime_error = any("error" in result or any(isinstance(check, dict) and "error" in check for check in result.values())
                        for checks in report["runtime_checks"].values() for result in checks.values())
    if passed != 160 or runtime_error:
        raise ValueError(f"Handoff: {passed}/160 paired cases passed; inspect case reports and runtime checks in {output}")
    print(f"Handoff: {passed}/160 paired cases passed", flush=True)


def acceptance_reasons(args, released, working):
    reasons = []
    if not args.handoff:
        reasons.append("Only the two-year comparison can be used for signoff")
    if not released.get("latest_stable_go") or released.get("build") != "go":
        reasons.append("Reference was not built from the latest published stable Go tag selected by the runner")
    if working.get("source") != "commit build" or working.get("build") != "rust":
        reasons.append("Candidate was not built by the runner from an identified clean Rust commit")
    if released["sha256"] == working["sha256"] or (
            released.get("commit") and released["commit"] == working.get("commit")):
        reasons.append("Reference and candidate must be distinct builds from distinct revisions")
    return reasons


def recheck_acceptance(args, output, released, working):
    tag, commit, _ = latest_go_release(output, args.timeout)
    if (tag, commit) != (released["tag"], released["commit"]):
        raise ValueError("Latest published stable Go release changed during comparison; rerun for signoff")
    if working["commit"] != command(["git", "rev-parse", "HEAD"]) or command(["git", "status", "--porcelain"]):
        raise ValueError("Candidate checkout changed during comparison; rerun from the clean proposed commit")
    for info in (released, working):
        if info["sha256"] != file_sha256(Path(info["path"])):
            raise ValueError(f"Binary changed during comparison: {info['path']}")


def run(args, output, report, owned):
    started = time.monotonic()
    released, report["released"] = release_binary(args, output)
    working, report["working"] = work_binary(args, output)
    report["diagnostic_reasons"] = acceptance_reasons(args, report["released"], report["working"])
    if report["diagnostic_reasons"]:
        report["acceptance"] = "not eligible"
        print("Diagnostic comparison only (not signoff): " + "; ".join(report["diagnostic_reasons"]), flush=True)
    report["phase_seconds"]["builds"] = time.monotonic() - started
    if args.handoff:
        handoff(args, output, report, owned, {"released": released, "working": working})
        if not report["diagnostic_reasons"]:
            recheck_acceptance(args, output, report["released"], report["working"])
        return
    reference = report["released"]["tag"] or report["released"]["version"]
    print(f"Reference: {reference}; comparison year: {args.year}", flush=True)
    started = time.monotonic()
    if args.snapshot:
        manifest, payloads = load_snapshot(args.snapshot.resolve(), args.year)
    else:
        manifest, payloads = cached_inputs(args, released, output, report["released"], owned, args.year)
    retain_snapshot(output / "snapshot", manifest, payloads)
    report["phase_seconds"]["inputs"] = time.monotonic() - started
    started = time.monotonic()
    with MappingReplay(payloads["mappings.json.zst"]) as mapping:
        servers = {}
        for name, binary in (("released", released), ("working", working)):
            server = start_replay(binary, name, args.year, payloads, mapping.url, output / f"{name}.log", report, owned)
            server.ready(args.year, min(args.timeout, 30))
            endpoints(server, args.year)
            servers[name] = server
        released_raw = matrix(servers["released"], output, "released", args.year)
        working_raw = matrix(servers["working"], output, "working", args.year)
        expected = parse_matrix(released_raw)
        compare(expected, parse_matrix(working_raw), output, "working")
        report["response_counts"] = {key: len(rows) for key, rows in expected.items()}
        report["warm_http_timings"] = measure(servers, expected, args.year, args.requests)
        restarted_matrices = {}
        for name, binary in (("released", released), ("working", working)):
            previous = servers[name]
            previous.stop()
            assert_no_fetch(previous.log)
            restarted = start_replay(binary, name, args.year, payloads, mapping.url, output / f"{name}-restart.log",
                                     report, owned, data=previous.data)
            restarted.ready(args.year, min(args.timeout, 30))
            restarted_matrices[name] = matrix(restarted, output, f"{name}-restart", args.year)
            clear_cache(restarted)
            restarted.stop()
            assert_no_fetch(restarted.log)
        for name, raw in restarted_matrices.items():
            compare(expected, parse_matrix(raw), output, f"{name}-restart")
    report["phase_seconds"]["comparison"] = time.monotonic() - started


def arguments(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ref-tag", default=os.environ.get("NATIVE_REF_TAG"),
                        help="Override automatic selection of the latest stable Go tag (diagnostic only)")
    parser.add_argument("--ref-binary", type=Path, help="Use a supplied reference executable (diagnostic only)")
    parser.add_argument("--ref-commit", help="Known full source revision of the supplied reference binary")
    parser.add_argument("--work-binary", type=Path, help="Use a supplied candidate executable (diagnostic only)")
    parser.add_argument("--work-commit", help="Known full source revision of the supplied working binary")
    parser.add_argument("--work-version", default=os.environ.get("BRIDGE_VERSION"),
                        help="Version to inject into a candidate build (or validate against a supplied binary)")
    parser.add_argument("--snapshot", type=Path, help="Saved snapshot directory; skips live capture")
    parser.add_argument("--prior-snapshot", type=Path,
                        help="Use with --snapshot to replay both frozen annual windows")
    parser.add_argument("--year", type=int, help="Select a single historical year; defaults to both latest complete years")
    parser.add_argument("--output", type=Path, help="New directory for retained results")
    parser.add_argument("--cache-dir", type=Path, default=Path(tempfile.gettempdir()) / "sab-native-binaries")
    parser.add_argument("--requests", type=int, default=25, help="Warm HTTP samples per season/build; 0 skips")
    parser.add_argument("--timeout", type=float, default=360, help="Build/capture deadline in seconds")
    args = parser.parse_args(argv)
    args.handoff = bool(args.prior_snapshot or (args.year is None and args.snapshot is None))
    if args.year is None:
        args.year = (json.loads((args.snapshot / "manifest.json").read_text()).get("year")
                     if args.snapshot else datetime.now(timezone.utc).year - 1)
    now = datetime.now(timezone.utc).year
    if type(args.year) is not int or not now-9 <= args.year < now:
        parser.error(f"--year must be between {now-9} and {now-1}")
    if args.prior_snapshot and (not args.snapshot or args.year != now-1):
        parser.error("--prior-snapshot requires --snapshot for the latest complete calendar year")
    for side in ("ref", "work"):
        commit = getattr(args, f"{side}_commit")
        if commit and (not getattr(args, f"{side}_binary") or not re.fullmatch(r"[0-9a-f]{40}", commit)):
            parser.error(f"--{side}-commit requires a full 40-digit revision and --{side}-binary")
    if args.requests < 0 or args.requests > 10000:
        parser.error("--requests must be between 0 and 10000")
    if not math.isfinite(args.timeout) or args.timeout <= 0:
        parser.error("--timeout must be positive and finite")
    if args.ref_tag:
        stable_tag(args.ref_tag)
    return args


def main(argv=None):
    output = None
    owned = []
    report = {"status": "failed", "acceptance": "failed", "phase_seconds": {}, "host": platform.platform(),
              "started_at": datetime.now(timezone.utc).isoformat()}
    started = time.monotonic()
    def interrupted(signum, _):
        raise KeyboardInterrupt(f"Signal {signum}")
    signal.signal(signal.SIGTERM, interrupted)
    try:
        args = arguments(argv)
        if args.output:
            selected = args.output.resolve()
            selected.mkdir(parents=True, exist_ok=False)
            output = selected
        else:
            output = Path(tempfile.mkdtemp(prefix="sab-regression-"))
        print(f"Regression artifacts: {output}", flush=True)
        report["year"] = args.year
        run(args, output, report, owned)
        report["status"] = "passed"
    except (OSError, ValueError, KeyError, TypeError, AttributeError, RuntimeError,
            subprocess.SubprocessError, KeyboardInterrupt) as error:
        report["error"] = str(error) or type(error).__name__
        print(f"FAIL: {report['error']}", file=sys.stderr, flush=True)
    finally:
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
        signal.signal(signal.SIGINT, signal.SIG_IGN)
        for server in reversed(owned):
            try:
                server.cleanup()
            except (OSError, subprocess.SubprocessError) as error:
                report["status"] = "failed"
                report.setdefault("cleanup_errors", []).append(str(error))
        report["elapsed_seconds"] = time.monotonic() - started
        if report["status"] == "passed" and report["acceptance"] != "not eligible":
            report["acceptance"] = "passed"
        if output and output.exists():
            write_json(output / "results.json", report)
            print(f"Results retained: {output}", flush=True)
        # Data artifacts are preserved in output/snapshot; writable runtime copies are disposable.
        for data in report.get("runtime_directories", []):
            shutil.rmtree(data, ignore_errors=True)
    if report["status"] == "passed":
        if report["acceptance"] == "passed":
            print("ACCEPTANCE PASS: latest stable Go vs. clean Rust commit; 160 paired cases and runtime checks passed")
        else:
            print("DIAGNOSTIC MATCH (not signoff): ordered responses, endpoints, persistence, clear, and shutdown")
        for name, seasons in report.get("warm_http_timings", {}).items():
            for season, timing in seasons.items():
                print(f"{name} {season}: median={timing['median_ms']:.3f}ms p95={timing['p95_ms']:.3f}ms n={timing['samples']}")
        return 0
    return 1


if __name__ == "__main__":
    sys.exit(main())
