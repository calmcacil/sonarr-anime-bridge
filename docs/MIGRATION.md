# Upgrade from v3 (Go) to v4 (Rust)

V4 replaces the entire server with a native Rust binary. Keep your Sonarr import-list URL, environment settings, port, container user and `/data` mount. No database conversion, cache clear or new volume is required. The `v3` image tag stays on Go. If you build from source, use the [Rust build instructions](DEVELOPMENT.md) instead of `go build`.

These steps assume an existing v3 installation. For older conventional Compose deployments, review [storage and identity](OPERATIONS.md#rootless-migration-and-rollback) first. Do not change container engines or storage layouts during the upgrade.

## Before stopping v3

1. Record the running image digest, configuration, UID/GID, volume name or bind path and ownership. Retain the previous image locally. Pull the [published v4 image](https://github.com/calmcacil/sonarr-anime-bridge/releases) by exact version or digest before stopping the service.
2. Capture health and two successful lists for a cached year. Replace the address and year as needed. Keep the same query parameters for both versions.

```sh
base=http://localhost:8080
year=2025
curl -fsS "$base/health"
curl -fsS "$base/list?year=$year&season=ALL" > before-all.json
curl -fsS "$base/list?year=$year&season=WINTER" > before-winter.json
```

## Switch the image

1. Suspend automatic updates and stop v3. Never run both writers on the same mount. Back up all of `/data` while stopped, including SQLite WAL and shared-memory files if present, compressed mappings and the `.meta.json` sidecar. Include any custom storage paths. Preserve ownership and verify the backup on an isolated copy.
2. Change only `image:` in your existing Compose service or `Image=` in the Quadlet. Use `ghcr.io/calmcacil/sonarr-anime-bridge:v4.0.0` for the initial release, or pin its verified digest. Keep the read-only root filesystem, dropped capabilities and `no-new-privileges`.
3. Recreate only that service. For the example Compose project, run `docker compose up -d --no-deps sonarr-seasonal`. For the example rootless Quadlet, run `systemctl --user daemon-reload` followed by `systemctl --user start sonarr-anime-bridge.service`. Do not remove the volume.

## Verify before resuming updates

Check `/server --version` and `/server --healthcheck` inside the container. Wait for both cache and resolver to report `ok` at `/health`. Repeat the two requests into `after-all.json` and `after-winter.json`. Compare ordered IDs, duplicates and titles. Check the request logs for `outcome=succeeded`: an upstream failure can return HTTP 200 with `[]`. Restart once and confirm the cached lists persist.

V4 supplies a fallback title when neither English nor romaji is usable. It refetches corrupt required null records, uses the final duplicate mapping source and warns once about malformed source IDs. Request-driven year work has a 90-second budget. Log consumers should retain validated fields on rejected requests and distinguish `scheduled`, `already_pending` and `rejected` outcomes.

## Roll back

Stop v4 completely. Restore the previous image digest, original configuration and mount, then start only v3. Repeat the health and list checks. If the data is damaged, stop all writers, preserve the failed files for diagnosis and restore the verified backup as a unit. Do not recursively change file ownership or clear the cache to fix startup.

The [Go archive](https://github.com/calmcacil/sonarr-anime-bridge/tree/golang-archive) preserves the full v3.2.1 source at `7613b10e62e9efcdbabbf34ef0b355c22841904b`. Use your retained image digest for immediate rollback, not a rebuild or a moving tag.
