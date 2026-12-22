# Preflight checks

Use `mise run docs` for documentation links. `mise run check` runs the source gate without containers; `mise run check-images` adds Docker builds and a build-context audit.

## Native release comparison

Run `mise run regression` on the submitting machine from a clean checkout of the proposed head. Compare with the latest published stable Go release (the archived v3 baseline) before merging the candidate or approving a Release Please PR. Check tag, commit, binary hashes and snapshot manifests in the retained evidence. Recheck those identities at signoff; an older result does not cover a changed build or release.

Use both most recent complete calendar years and the December before the older year. The external 30-day cache lives under `${XDG_CACHE_HOME:-$HOME/.cache}/sonarr-anime-bridge/native-regression/v1/`. Do not recapture between builds. Use the same mapping bytes throughout and derive the newer window's December from the full older year.

For signoff, let the runner select and build the latest published stable Go tag and the clean Rust commit. With frozen inputs, pass `--snapshot` and `--prior-snapshot` but no tag or binary overrides. A dirty checkout or supplied binaries produce diagnostic evidence only.

To diagnose two frozen windows offline:

```sh
mise exec -- ./testdata/native-regression.sh \
  --ref-tag v3.2.1 --ref-commit 7613b10e62e9efcdbabbf34ef0b355c22841904b \
  --ref-binary /path/to/released-server --work-binary /path/to/working-server \
  --snapshot /path/to/newer-window --prior-snapshot /path/to/older-window \
  --output /path/to/new-results
```

The example pins the Go reference. Compare against the current stable Rust release separately when release-to-release evidence is needed. Use a single `--snapshot` without `--prior-snapshot` for focused investigation only.

Require 160 paired cases: both years, five seasons, two categories, unrestricted and default-restricted lists, explicit country CSV and `ALL` override, before and after restart. Check readiness, successful request logs and no warm year fetches. Compare ordered IDs and titles, retaining duplicates. Inspect raw responses for every discrepancy, trace affected records back to the frozen input and mapping, and rerun the full comparison after fixes. Do not accept matching counts or degraded empty lists. Record the [intentional corrections](../specs/native-rust-parity/TECH.md#rust-corrections) separately.

## Paired RSS and rollback

Use the Native comparison workflow on amd64. Run the same command on an idle Linux arm64 host, using the `snapshot` directory from the workflow artifact:

```sh
mise exec go@1.27.5 -- python3 scripts/native_comparison.py --snapshot /path/to/snapshot --output /path/to/new-results
```

Run from a clean commit. Omit `--snapshot` to use the annual cache. To investigate one window, pass `--scenario rollback`, `steady`, `winter`, `cold` or `refresh`. Retain the revisions, binary hashes, timer patches, input manifest, raw samples and summaries. Compare five alternating pairs on each host. Investigate mismatches, latency regressions and noisy results before approving the change or release.

Only the refresh window uses disposable builds with both daily mapping timers shortened to 30 seconds. Check the two recorded patches before accepting the results. Never deploy those builds. Use unmodified binaries for the other windows and the two-year gate.

## Rootless runtime acceptance

`testdata/rootless-smoke.sh ENGINE IMAGE` exercises disposable rootless Docker or Podman. Both engines must accept the same candidate on amd64 and arm64 before promotion. Also exercise the conventional explicit-user bind. Follow the [rollback procedure](OPERATIONS.md#rootless-migration-and-rollback) on isolated copies and the [paired memory procedure](../specs/native-rust-parity/TECH.md#testing-and-validation) on each native architecture. Do not run acceptance against production storage.
