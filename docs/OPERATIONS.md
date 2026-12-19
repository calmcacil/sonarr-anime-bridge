# Operations

```sh
curl -sS -i http://localhost:8080/health
docker compose logs --tail=200 sonarr-seasonal
```

`/health` returns 200 if SQLite is reachable and the resolver is loaded. Cache `warming` is informational. A degraded resolver or unhealthy cache returns 503. If mappings cannot load, check outbound HTTPS and the mapping path; `/list` cannot resolve titles until the resolver recovers.

A cache miss waits for AniList; failure can return HTTP 200 with `[]`. A stale year remains usable while it refreshes. Winter results can grow after prior-year backfill. Do not clear the database to enable country filtering: restricted requests refresh legacy rows automatically.

## Structured logs

JSON logs go to stderr. Check task outcome, trigger, duration and failure stage to distinguish an empty result from a failed fetch. Use `LOG_LEVEL=debug` for page, filter and mapping detail.

## Debug endpoints

With `DEBUG_ENDPOINTS_ENABLED=true`, `GET /cache/stats` reports cache counters and `POST /cache/clear` clears cached years. If `ADMIN_TOKEN` is set, send `Authorization: Bearer <token>`. Keep these endpoints private. Clearing forces new upstream fetches; it is not a first-line recovery step.

## Rootless migration and rollback

Record the current image digest, engine, identity and mount. Stop the old writer and back up `/data` consistently. Never run two writers on one mount. A new named volume selects different data; changing the image does not migrate or restore storage.

Use the [recipe for your engine](../README.md#rootless-deployment-recipes). Conventional binds must already exist and be readable and writable; Podman keep-id maps the image user to the invoking account. Rootless Docker uses a named volume. Do not recursively change ownership or delete a volume to fix startup.

The `golang-archive` branch preserves the full Go source and build tooling at `v3.2.1` (`7613b10e62e9efcdbabbf34ef0b355c22841904b`). Use the previously running image digest for rollback, not a rebuild or the mutable `v3` tag.

Before switching from Go to Rust:

1. Record the running image digest, settings, file ownership and an ordered `/list` response for a cached year and winter. Retain the Go image by digest, not a moving tag.
2. Stop the service and disable automatic restarts during the switch. Back up the entire mount, including any SQLite WAL files, the compressed mappings and `.meta.json` sidecar. Verify the backup on an isolated copy before proceeding.
3. Start only the candidate digest with the same identity, mount, port and settings. Keep the root filesystem read-only, drop all capabilities and retain `no-new-privileges`. Do not convert or clear the database.
4. Check `/server --version`, `/server --healthcheck` and `/health`. Wait for both checks to report `ok`. Compare the recorded lists, including order, duplicate IDs and titles. Check request logs for `outcome=succeeded`; HTTP 200 alone does not rule out an upstream failure. Restart once and confirm the cached lists persist.

If a check fails, stop Rust completely before starting the retained Go digest with the original settings and mount. Repeat the health and list checks. If the files are damaged, stop all writers, preserve the failed data for diagnosis and restore the verified backup as a unit. A healthcheck reports readiness, not a restart trigger.
