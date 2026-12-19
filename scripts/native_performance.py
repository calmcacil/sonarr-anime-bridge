#!/usr/bin/env python3
"""Measure five paired native workloads or rehearse Go -> Rust -> Go rollback on Linux."""

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import math
import os
from pathlib import Path
import platform
import shutil
import signal
import sqlite3
import stat
import statistics
import sys
import tempfile
import threading
import time

import native_regression as n
from native_replay import origin


PAIRS = 5
SAMPLE_SECONDS = 0.02
MAX_SAMPLE_GAP = 0.20
REFRESH_SECONDS = 30
MAPPING = "mappings.json.zst"
ERRORS = (*n.REPLAY_ERRORS, sqlite3.Error, ImportError, RecursionError)


def require(condition, message):
    if not condition:
        raise ValueError(message)


@contextmanager
def mapping_origin(original, changed=None):
    calls = []

    class Handler(BaseHTTPRequestHandler):
        def serve(self, send_body):
            now = time.monotonic()
            revised = changed is not None and now >= server.change_at
            tag, payload = ('"changed"', changed) if revised else ('"snapshot"', original)
            calls.append({"time": now, "method": self.command, "path": self.path, "etag": tag})
            if self.path != f"/{MAPPING}":
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("ETag", tag)
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            if send_body:
                self.wfile.write(payload)

        def do_HEAD(self):
            self.serve(False)

        def do_GET(self):
            self.serve(True)

        def log_message(self, *_):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.change_at = math.inf
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server, f"http://127.0.0.1:{server.server_port}/{MAPPING}", calls
        finally:
            server.shutdown()
            thread.join()


def changed_mapping(raw, rows):
    from compression import zstd

    def title(row):
        names = row.get("title") or {}
        return names.get("english") or names.get("romaji")

    # Pick one already mapped source with an unambiguous occurrence in the ALL list.
    titles = Counter(map(title, rows))
    anilist_ids = Counter(row["id"] for row in rows)
    mal_ids = Counter(row.get("idMal") for row in rows)
    mappings, _ = json.JSONDecoder().raw_decode(zstd.decompress(raw).decode().lstrip())
    require(isinstance(mappings, dict), "Frozen mapping is not an object")
    for row in rows:
        anilist = row["id"]
        mal = row.get("idMal")
        duration = row.get("duration")
        name = title(row)
        if (not name or titles[name] != 1 or anilist_ids[anilist] != 1
                or row.get("format") not in ("TV", "ONA") or (duration is not None and duration <= 10)):
            continue
        targets = (mappings.get(f"anilist:{anilist}"), mappings.get(f"mal:{mal}"))
        if not any(isinstance(source, dict) and any(key.startswith("tvdb_show:") for key in source)
                   for source in targets):
            continue
        if type(mal) is int and mal > 0:
            if mal_ids[mal] != 1:
                continue
            key = f"mal:{mal}"
        else:
            key = f"anilist:{anilist}"
        replacement = 2_000_000_000
        mappings.pop(key, None)
        mappings[key] = {f"tvdb_show:{replacement}:s1": {"1": "1"}}
        data = zstd.compress(json.dumps(mappings, separators=(",", ":")).encode())
        return data, {"anilist_id": anilist, "source": key, "title": name, "tvdb_id": replacement}
    raise ValueError("No unique mapped TV/ONA occurrence for changed-mapping refresh")


def fetch_plan(rows, years):
    batches = []
    for year in years:
        count = max(1, math.ceil(len(rows[year]) / 200))
        require(count <= 25, f"Frozen year {year} exceeds AniList's 100-page replay limit")
        batches.extend({"y": year, "perPage": 50, **{f"p{i}": first + i for i in range(4)}}
                       for first in range(1, count * 4, 4))
    return batches


def check_fetches(calls, expected):
    actual = [call["variables"] for call in calls]
    require(actual == expected, f"Unexpected AniList batch sequence: {actual!r}, expected {expected!r}")


def check_mapping_calls(calls, expected):
    actual = [(call["method"], call["etag"]) for call in calls]
    require(actual == expected and all(c["path"] == f"/{MAPPING}" for c in calls),
            f"Unexpected mapping request sequence: {actual!r}, expected {expected!r}")


def check_events(log, year, requests, fetched_years, *, refresh=False):
    events = [event for _, event in n.log_events(log)]
    lists = [e for e in events if e.get("task") == "request" and e.get("route") == "/list"]
    expected = Counter((req["season"], req.get("count")) for req in requests)
    actual = Counter((e.get("season"), e.get("result_count")) for e in lists)
    require(actual == expected and all(
        (e.get("method"), e.get("status"), e.get("outcome"), e.get("cache_state"), e.get("year"),
         e.get("category")) == ("GET", 200, "succeeded", "hit", year, "series") for e in lists
    ), f"Missing or nonmatching non-degraded list completion events: {log}")
    jobs = [e for e in events if e.get("task") == "year_fetch" and e.get("outcome") == "started"]
    require([e.get("year") for e in jobs] == fetched_years, f"Unexpected year fetch starts: {log}")
    scheduled = [e for e in events if e.get("task") == "mapping_refresh"]
    outcomes = [e.get("outcome") for e in scheduled]
    require(outcomes == (["started", "succeeded"] if refresh else []),
            f"Unexpected mapping refresh outcomes: {outcomes!r}; see {log}")
    require(not any(e.get("level", "").upper() == "ERROR" for e in events), f"Server logged an error: {log}")


def wait_for(probe, deadline, message):
    while time.monotonic() < deadline:
        if result := probe():
            return result
        time.sleep(SAMPLE_SECONDS)
    raise TimeoutError(message)


def wait_ready(server, year, deadline):
    # Probe health after prewarm so the 100 ms connection retry cannot mask startup time.
    wait_for(lambda: any(e.get("task") == "prewarm" and e.get("outcome") == "succeeded"
                         for _, e in n.log_events(server.log)), deadline,
             f"Prewarm did not succeed: {server.log}")
    return server.ready(year, max(0, deadline - time.monotonic()))


def wait_until(start, seconds):
    delay = start + seconds - time.monotonic()
    require(delay >= 0, f"Work exceeded the {seconds}s workload boundary")
    time.sleep(delay)


@contextmanager
def sample_rss(pid, start, samples):
    done = threading.Event()
    errors = []
    status = Path(f"/proc/{pid}/status")

    def sample():
        try:
            while not done.is_set():
                at = time.monotonic() - start
                with status.open() as stream:
                    for line in stream:
                        if line.startswith("VmRSS:"):
                            samples.append((at, int(line.split()[1])))
                            break
                    else:
                        raise ValueError(f"No VmRSS in {status}")
                done.wait(SAMPLE_SECONDS)
        except (OSError, ValueError) as error:
            errors.append(str(error))

    thread = threading.Thread(target=sample)
    thread.start()
    try:
        yield
    finally:
        done.set()
        thread.join()
    require(not errors, f"RSS sampling failed: {errors!r}")


def sample_window(samples, limits):
    start, end = limits
    window = [(t, v) for t, v in samples if start <= t < end]
    times = [start, *(t for t, _ in window), end]
    require(window and max(b - a for a, b in zip(times, times[1:])) <= MAX_SAMPLE_GAP,
            f"RSS sampling gap exceeds {MAX_SAMPLE_GAP}s in {limits}")
    return [rss for _, rss in window]


def request_list(server, year, season, start):
    at = time.monotonic()
    try:
        raw, headers, status, error = server.exchange(n.list_path(year, season))
        result = {"status": status, "content_type": headers.get("Content-Type")}
        if error is not None:
            result["error"] = error
    except ERRORS as error:
        raw, result = None, {"error": str(error)}
    result.update(season=season, start_s=at - start, ms=(time.monotonic() - at) * 1000)
    return result, raw


def report_requests(dest, captured, result):
    parsed = []
    for index, (request, raw) in enumerate(captured, 1):
        result["requests"].append(request)
        if raw is not None:
            name = f"{index:02d}-{request['season']}.json"
            (dest / name).write_bytes(raw)
            request.update(body=name, digest=n.sha256(raw))
        try:
            require("error" not in request, request.get("error"))
            require(request["status"] == 200 and request["content_type"] == "application/json",
                    f"Unexpected HTTP status/content type: {request['status']} {request['content_type']}")
            rows = json.loads(raw)
            n.check_response_rows(rows, nonempty=request["season"] in ("ALL", "WINTER"), require_title=True)
            request["count"] = len(rows)
            parsed.append(rows)
        except ERRORS as error:
            request["error"] = str(error)
    require(not any("error" in req for req in result["requests"]), f"List request failed: {dest}")
    times = sorted(req["ms"] for req in result["requests"])
    result.update(median_ms=statistics.median(times), p95_ms=times[math.ceil(0.95 * len(times)) - 1])
    return parsed


def check_changed_list(before, after, target):
    positions = [i for i, row in enumerate(before) if row["title"] == target["title"]]
    require(len(positions) == 1 and all(r["tvdbId"] != target["tvdb_id"] for r in before),
            "Expected one original target occurrence and no replacement ID before refresh")
    pos = positions[0]
    expected = before.copy()
    expected[pos] = {**before[pos], "tvdbId": target["tvdb_id"]}
    require(after == expected, "Changed mapping did not replace exactly the expected list occurrence")
    return {"position": pos, "before": before[pos], "after": after[pos]}


def workload(scenario, year, rows):
    if scenario == "cold":
        fetches = fetch_plan(rows, [year, year - 1])
        request_at = math.ceil((len(fetches) - 1) * 2.3) + 3
        return {"peak_kib": [0, request_at]}, [request_at], request_at + 1, fetches
    if scenario == "refresh":
        return {"peak_kib": [28, 39]}, [2, 38], 39, []
    windows = {"peak_kib": [2, 5]}
    if scenario == "steady":
        windows.update(prewarm_kib=[1, 2], warm_kib=[4, 5])
    return windows, [2], 5, []


def run_side(dest, scenario, binary, year, payloads, rows, changed, target, schedule):
    dest.mkdir()
    windows, request_times, end, fetches = schedule
    samples, captured = [], []
    result = {"requests": [], "errors": [], "fetches": None}
    with tempfile.TemporaryDirectory(prefix="sab-performance-") as tmp, \
            mapping_origin(payloads[MAPPING], changed) as (mapping, url, mapping_calls), origin(rows) as calls:
        data = Path(tmp) / "data"
        try:
            if scenario == "cold":
                data.mkdir()
            else:
                n.seed_data(data, year, payloads, url)
            start = time.monotonic()
            result["started_monotonic"] = start
            if changed is not None:
                mapping.change_at = start + REFRESH_SECONDS
            server = n.Server(binary, data, year, url, dest / "events.log")
            try:
                with sample_rss(server.process.pid, start, samples):
                    wait_ready(server, year, start + (request_times[0] if scenario == "cold" else 1))
                    result["ready_s"] = time.monotonic() - start

                    def request(season):
                        return request_list(server, year, season, start)

                    for at in request_times:
                        wait_until(start, at)
                        if scenario == "winter":
                            with ThreadPoolExecutor(max_workers=8) as pool:
                                captured.extend(pool.map(request, ["WINTER"] * 32))
                        elif scenario == "steady":
                            captured.extend(map(request, n.SEASONS * 4))
                            require(time.monotonic() < start + windows["warm_kib"][0],
                                    "Warm RSS window began before steady traffic finished")
                        else:
                            captured.append(request("ALL"))
                    wait_until(start, end)
                server.stop()
            finally:
                server.cleanup()
        except ERRORS as error:
            result["errors"].append(str(error))
        try:
            if captured:
                lists = report_requests(dest, captured, result)
            if not result["errors"]:
                check_events(server.log, year, result["requests"], [year, year - 1] if fetches else [],
                             refresh=scenario == "refresh")
                check_fetches(calls, fetches)
                expected = [("GET" if scenario == "cold" else "HEAD", '"snapshot"')]
                if scenario == "refresh":
                    expected.extend([("HEAD", '"changed"'), ("GET", '"changed"')])
                check_mapping_calls(mapping_calls, expected)
                if scenario == "refresh":
                    require(mapping_calls[1]["time"] >= mapping.change_at
                            and mapping_calls[2]["time"] < start + request_times[-1],
                            "Changed mapping download did not occur inside the refresh window")
                    require((data / MAPPING).read_bytes() == changed, "Changed mappings not persisted")
                    sidecar = json.loads((data / (MAPPING + ".meta.json")).read_text())
                    require(sidecar.get("etag") == '"changed"', "Changed mapping ETag not persisted")
                    result["mapping_change"] = check_changed_list(*lists, target)
                else:
                    require((data / MAPPING).read_bytes() == payloads[MAPPING], "Frozen mappings changed")
                for name, limits in windows.items():
                    values = sample_window(samples, limits)
                    result[name] = max(values) if name == "peak_kib" else statistics.median(values)
        except ERRORS as error:
            result["errors"].append(str(error))
        finally:
            result["fetches"] = len(calls)
            result["mapping_fetches"] = sum(c["method"] == "GET" for c in mapping_calls)
            n.write_json(dest / "rss.json", samples)
            n.write_json(dest / "upstream.json", calls)
            n.write_json(dest / "mapping.json", mapping_calls)
            n.write_json(dest / "result.json", result)
    return result


def summary_values(values):
    return {"values": values, "median": statistics.median(values), "min": min(values), "max": max(values)}


def paired(output, report, scenario, binaries, year, payloads, rows, changed, target, schedule):
    digests = None
    for pair_number in range(1, PAIRS + 1):
        order = ["go", "rust"] if pair_number % 2 else ["rust", "go"]
        pair = {"pair": pair_number, "order": order}
        for name in order:
            result = run_side(output / f"{pair_number}-{name}", scenario, binaries[name], year, payloads,
                              rows, changed, target, schedule)
            pair[name] = result
            report["errors"].extend(f"Pair {pair_number} {name}: {error}" for error in result["errors"])
        report["pairs"].append(pair)
        n.write_json(output / "pairs.json", report["pairs"])
        if any(pair[name]["errors"] for name in order):
            continue
        a, b = (pair[name] for name in ("go", "rust"))
        go, rust = ([(r["season"], r["digest"]) for r in side["requests"]] for side in (a, b))
        if go != rust or (digests is not None and digests != go):
            report["errors"].append(f"Pair {pair_number}: list response digests differ")
        digests = go
        if (a["fetches"], a["mapping_fetches"]) != (b["fetches"], b["mapping_fetches"]):
            report["errors"].append(f"Pair {pair_number}: upstream fetch counts differ")

    if any(pair[name]["errors"] for pair in report["pairs"] for name in ("go", "rust")):
        return
    for key in (*schedule[0], "median_ms", "p95_ms", "ready_s"):
        go, rust = ([p[name][key] for p in report["pairs"]] for name in ("go", "rust"))
        deltas = [b - a for a, b in zip(go, rust)]
        metric = report["metrics"][key] = {"go": summary_values(go), "rust": summary_values(rust),
                                          "paired_deltas": deltas, "median_delta": statistics.median(deltas)}
        if key in ("median_ms", "p95_ms", "ready_s"):
            if metric["rust"]["median"] > metric["go"]["median"]:
                report["errors"].append(f"Latency regression: {key}")
        elif (scenario != "steady" or key != "peak_kib") and max(deltas) >= 0:
            report["errors"].append(f"RSS reduction not consistent across all five pairs: {key}")


def database(data):
    return sqlite3.connect((data / "cache.db").as_uri() + "?mode=ro", uri=True, timeout=1)


def year_records(db):
    return {year: (raw, fetched_at, last_hit) for year, raw, fetched_at, last_hit in db.execute(
        "SELECT year, data, fetched_at, last_hit FROM year_cache")}


def inspect_data(data, output):
    with closing(database(data)) as db:
        integrity = [row[0] for row in db.execute("PRAGMA integrity_check")]
        records = year_records(db)
        history = db.execute("SELECT tvdb_id, anilist_id, title, season, year, first_seen_at, starts_at "
                             "FROM seen_mappings ORDER BY tvdb_id, season, year").fetchall()
    files = {}
    for path in data.iterdir():
        info = path.stat()
        files[path.name] = {"uid": info.st_uid, "gid": info.st_gid, "mode": oct(stat.S_IMODE(info.st_mode))}
        if path.name in (MAPPING, MAPPING + ".meta.json"):
            files[path.name]["sha256"] = n.file_sha256(path)
    n.write_json(output / "integrity.json", integrity)
    n.write_json(output / "history.json", history)
    n.write_json(output / "files.json", files)
    n.write_json(output / "years.json", {year: {"digest": n.sha256(raw), "fetched_at": fetched_at,
                                                "last_hit": last_hit, "count": len(n.parse_shows(raw))}
                                        for year, (raw, fetched_at, last_hit) in records.items()})
    require(integrity == ["ok"], f"SQLite integrity check failed: {output}")
    return records, history, files


def discovery_ids(data, year, season):
    with closing(database(data)) as db:
        return {row[0] for row in db.execute("SELECT tvdb_id FROM seen_mappings WHERE year=? AND season=?",
                                              (year, season))}


def rollback(output, report, binaries, year, payloads, rows):
    report["rollback"] = stages = {}
    with tempfile.TemporaryDirectory(prefix="sab-rollback-") as tmp, \
            mapping_origin(payloads[MAPPING]) as (_, url, mapping_calls), origin(rows) as calls:
        data = Path(tmp) / "data"
        data.mkdir()
        for stage, name, years in (("before", "go", [year, year - 1]), ("rust", "rust", [year]),
                                   ("after", "go", [])):
            dest = output / stage
            dest.mkdir()
            if stage == "rust":
                backup = output / "backup"
                shutil.copytree(data, backup)
                backup_evidence = output / "backup-evidence"
                backup_evidence.mkdir()
                require(inspect_data(backup, backup_evidence) == before, "Stopped Go backup differs from live copy")
                # A harmless unknown field distinguishes a replacement from a timestamp-only update.
                stale_rows = n.parse_shows(before[0][year][0], nonempty=True)
                marker = "_native_performance_stale"
                require(marker not in stale_rows[0], "Stale-row marker already present in the frozen data")
                stale_rows[0][marker] = True
                with closing(sqlite3.connect(data / "cache.db")) as db:
                    db.execute("UPDATE year_cache SET data=?, fetched_at=0 WHERE year=?",
                               (json.dumps(stale_rows).encode(), year))
                    db.commit()
            first_fetch, first_mapping = len(calls), len(mapping_calls)
            result = stages[stage] = {"build": name, "requests": [], "errors": []}
            captured = []
            start = time.monotonic()
            started_at = int(time.time())
            try:
                server = n.Server(binaries[name], data, year, url, dest / "events.log")
                try:
                    wait_ready(server, year, start + 30)
                    result["ready_s"] = time.monotonic() - start
                    health, _ = server.request("/health")
                    (dest / "health.json").write_bytes(health)
                    result["health_digest"] = n.sha256(health)
                    require(json.loads(health) == {"status": "ok", "checks": {
                        "cache": {"status": "ok"}, "resolver": {"status": "ok"}}},
                        f"Unexpected healthy response: {dest}")
                    for season in ("ALL", "WINTER"):
                        request = request_list(server, year, season, start)
                        captured.append(request)
                        if stage == "before" and request[1] is not None:
                            expected_ids = {r["tvdbId"] for r in n.response_array(request[1], nonempty=True)}
                            wait_for(lambda: discovery_ids(data, year, season) == expected_ids, time.monotonic() + 5,
                                     f"Go did not commit {season} discovery before rollback")
                    server.stop()
                finally:
                    server.cleanup()
                report_requests(dest, captured, result)
                check_events(server.log, year, result["requests"], years)
                check_fetches(calls[first_fetch:], fetch_plan(rows, years))
                check_mapping_calls(mapping_calls[first_mapping:], [
                    ("GET" if stage == "before" else "HEAD", '"snapshot"')])
                evidence = inspect_data(data, dest)
                records, history, files = evidence
                require(set(records) == {year, year - 1} and history, f"Missing cache or discovery rows: {dest}")
                require(files[MAPPING]["sha256"] == n.sha256(payloads[MAPPING]), f"Wrong mapping bytes: {dest}")
                if stage == "before":
                    before = evidence
                else:
                    require((history, files) == before[1:], f"Discovery history or file identity changed: {dest}")
                    prior = rust_records if stage == "after" else before[0]
                    for y, (raw, fetched, hit) in records.items():
                        old_raw, old_fetched, old_hit = prior[y]
                        require(hit >= old_hit > 0, f"Last hit lost for {y}: {dest}")
                        if stage == "rust" and y == year:
                            parsed = n.parse_shows(raw, nonempty=True)
                            require(started_at <= fetched <= int(time.time()) and marker not in parsed[0]
                                    and [r["id"] for r in parsed] == [r["id"] for r in rows[year]],
                                    "Rust did not commit a complete replacement for the stale Go row")
                            result["committed_refresh"] = {"year": year, "previous_fetched_at": 0,
                                                           "fetched_at": fetched, "digest": n.sha256(raw)}
                        else:
                            require((raw, fetched) == (old_raw, old_fetched), f"Unrefreshed year {y} changed: {dest}")
                    if stage == "rust":
                        rust_records = records
                    require(result["health_digest"] == stages["before"]["health_digest"] and
                            [r["digest"] for r in result["requests"]] ==
                            [r["digest"] for r in stages["before"]["requests"]],
                            f"Health or ordered list bodies changed: {dest}")
            except ERRORS as error:
                result["errors"].append(str(error))
                raise
            finally:
                result["fetches"] = len(calls) - first_fetch
                n.write_json(dest / "upstream.json", calls[first_fetch:])
                n.write_json(dest / "mapping.json", mapping_calls[first_mapping:])
                n.write_json(dest / "result.json", result)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("snapshot", "go", "rust", "output"):
        parser.add_argument(f"--{flag}", type=Path, required=True)
    parser.add_argument("--scenario", choices=("steady", "cold", "winter", "refresh", "rollback"), required=True)
    args = parser.parse_args(argv)
    output = None
    report = {"scenario": args.scenario, "passed": False, "errors": [], "pairs": [], "metrics": {}}

    def interrupt(signum, _):
        raise KeyboardInterrupt(f"Signal {signum}")

    signal.signal(signal.SIGTERM, interrupt)
    try:
        args.output.mkdir(parents=True)
        output = args.output.resolve()
        require(sys.platform == "linux", "Native performance evidence requires Linux")
        year = json.loads((args.snapshot / "manifest.json").read_text())["year"]
        require(type(year) is int, "Snapshot manifest year is not an integer")
        manifest, payloads = n.load_snapshot(args.snapshot, year)
        rows = {y: n.parse_shows(payloads[f"{y}.json"]) for y in (year, year - 1)}
        info = {name: n.binary_info(getattr(args, name)) for name in ("go", "rust")}
        binaries = {name: Path(meta["path"]) for name, meta in info.items()}
        schedule = workload(args.scenario, year, rows)
        changed, target = None, None
        if args.scenario == "refresh":
            changed, target = changed_mapping(payloads[MAPPING], rows[year])
            target.update(sha256=n.sha256(changed), available_at_s=REFRESH_SECONDS)
            (output / "changed-mappings.json.zst").write_bytes(changed)
        n.write_json(output / "conditions.json", {
            "scenario": args.scenario, "platform": platform.platform(), "architecture": platform.machine(),
            "started_at": datetime.now(timezone.utc).isoformat(), "timezone": "UTC", "snapshot": manifest,
            "binaries": info, "limits": Path("/proc/self/limits").read_text(),
            "allocator": {key: value for key, value in os.environ.items()
                          if key.startswith(("MALLOC_", "GOMEMLIMIT", "GOGC", "GLIBC_TUNABLES"))},
            "settings": {"prewarm_years": [year, year - 1], "include_types": ["TV", "ONA"],
                         "default_countries": "", "filter_future": True},
            "sampling_seconds": SAMPLE_SECONDS, "maximum_sample_gap_seconds": MAX_SAMPLE_GAP,
            "windows_seconds": schedule[0] if args.scenario != "rollback" else {},
            "requests_at_seconds": schedule[1] if args.scenario != "rollback" else [],
            "changed_mapping": target,
        })
        if args.scenario == "rollback":
            rollback(output, report, binaries, year, payloads, rows)
        else:
            paired(output, report, args.scenario, binaries, year, payloads, rows, changed, target, schedule)
        for name, binary in binaries.items():
            require(n.file_sha256(binary) == info[name]["sha256"], f"{name} binary changed during measurement")
        report["passed"] = not report["errors"]
    except (*ERRORS, KeyboardInterrupt) as error:
        report["errors"].append(str(error) or type(error).__name__)
    finally:
        if output is not None:
            n.write_json(output / "summary.json", report)
            print(f"Evidence: {output / 'summary.json'}", flush=True)
    for error in report["errors"]:
        print(f"FAIL: {error}", file=sys.stderr)
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
