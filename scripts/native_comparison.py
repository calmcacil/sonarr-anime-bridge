"""Build a native pair, freeze one workload, and run selected measurement windows."""

import argparse
from datetime import datetime, timezone
import difflib
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile

import native_regression as n


TIMERS = {
    'go': ('internal/scheduler/scheduler.go', 'mappingRefreshInterval        = 24 * time.Hour',
           'mappingRefreshInterval        = 30 * time.Second'),
    'rust': ('src/mapping/mod.rs', 'const REFRESH: Duration = Duration::from_secs(24 * 60 * 60);',
             'const REFRESH: Duration = Duration::from_secs(30);'),
}
SCENARIOS = ('rollback', 'steady', 'winter', 'cold', 'refresh')


def shorten_timer(source, language, evidence):
    name, old, new = TIMERS[language]
    path = source / name
    before = path.read_text()
    if before.count(old) != 1:
        raise ValueError(f'Cannot identify the daily mapping timer in {name}')
    after = before.replace(old, new)
    patch = difflib.unified_diff(before.splitlines(True), after.splitlines(True), 'a/' + name, 'b/' + name)
    (evidence / f'{language}.patch').write_text(''.join(patch))
    path.write_text(after)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--snapshot', type=Path)
    parser.add_argument('--scenario', choices=SCENARIOS)
    parser.add_argument('--timeout', type=int, default=900)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True)
    scenarios = [args.scenario] if args.scenario else SCENARIOS
    year = datetime.now(timezone.utc).year - 1
    commit = n.command(['git', 'rev-parse', 'HEAD'])
    if n.command(['git', 'status', '--porcelain', '--untracked-files=no']):
        raise ValueError('Run the comparison from a clean revision')
    with tempfile.TemporaryDirectory(prefix='native-pair-') as directory:
        work = Path(directory)
        tag, reference, repo = n.latest_go_release(work, args.timeout)
        identities = {'tag': tag, 'reference': reference, 'candidate': commit, 'host': platform.platform(),
                      'go': n.command(['go', 'version']), 'rust': n.command(['rustc', '-Vv'])}
        n.write_json(output / 'revisions.json', identities)
        builds = {}
        for language, revision, tree, version in [('go', reference, repo, tag),
                                                  ('rust', commit, n.ROOT, 'native-candidate')]:
            source = work / language
            source.mkdir()
            n.extract_source(tree, revision, source, args.timeout)
            for variant in ('normal', 'refresh'):
                if variant == 'refresh':
                    if 'refresh' not in scenarios:
                        continue
                    shorten_timer(source, language, output)
                binary = work / f'{language}-{variant}'
                n.build_binary(source, binary, version, language == 'rust', args.timeout)
                info = n.binary_info(binary)
                if info['version'] != version:
                    raise ValueError(f'Incorrect binary version: {info}')
                builds[binary.name] = info
        n.write_json(output / 'binaries.json', builds)
        if args.snapshot:
            manifest, payloads = n.load_snapshot(args.snapshot, year)
        else:
            go = builds['go-normal']
            manifest, payloads = n.cached_inputs(args, Path(go['path']), output,
                                                dict(go, tag=tag, commit=reference, latest_stable_go=True), [], year)
        snapshot = output / 'snapshot'
        n.retain_snapshot(snapshot, manifest, payloads)
        failed = []
        for scenario in scenarios:
            variant = 'refresh' if scenario == 'refresh' else 'normal'
            print(f'Running {scenario} on {platform.machine()} ({variant} binaries)', flush=True)
            result = subprocess.run(
                [sys.executable, str(n.ROOT / 'scripts/native_performance.py'),
                 '--go', builds['go-' + variant]['path'], '--rust', builds['rust-' + variant]['path'],
                 '--snapshot', str(snapshot), '--scenario', scenario, '--output', str(output / scenario)],
                env=dict(os.environ, TZ='UTC'))
            if result.returncode:
                failed.append(scenario)
        if n.latest_go_release(work, args.timeout)[:2] != (tag, reference) or n.command(['git', 'rev-parse', 'HEAD']) != commit:
            raise ValueError('Reference or candidate changed during measurement')
        if failed:
            raise SystemExit('Comparison failed: ' + ', '.join(failed))


if __name__ == '__main__':
    main()
