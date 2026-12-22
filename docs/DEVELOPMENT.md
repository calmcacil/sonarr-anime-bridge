# Development

Install [mise](https://mise.jdx.dev/installing-mise.html), GNU Make and a C toolchain for the bundled SQLite and zstd libraries. Review `mise.toml`, then run `mise trust mise.toml` and `mise install` from the repository root. The server and container verification helper are Rust binaries. The regression task builds the latest published stable Go release (the archived v3 baseline) and therefore needs a Go compiler.

## Commands

| Command | Purpose |
| --- | --- |
| `mise exec -- cargo build --release --locked` | Build `target/release/server` for the host. Set `BRIDGE_VERSION` at build time to override `dev`. |
| `mise run check` | Check source, dependencies, builds, workflows, scripts and documentation links. |
| `mise run check-images` | Add image builds, native version validation and the build-context audit. |
| `mise run regression` | Compare the latest published stable Go release with the working tree on frozen inputs. |
| `mise run docs` | Validate local documentation links. |

For an isolated run, use an existing writable directory under the system temporary directory for both paths:

```sh
data=$(mktemp -d)
CACHE_DB_PATH="$data/cache.db" MAPPING_PATH="$data/mappings.json.zst" \
  target/release/server
```

This starts a real server on port 8080 and contacts the upstream services. Use [preflight](PREFLIGHT_TEST.md) for offline replay. Docker with Buildx is needed for image checks, not the source gate. Keep local evidence outside the checkout.

## Dependency updates

Review the weekly Dependabot group together with the read-only tool update report. When the Rust builder changes, run `python3 scripts/tool_pins.py sync-rust` from the repository root on the dependency branch. Review the resulting pins, install them with `mise install` and verify the locked native build. Keep Release Please in charge of release versions and the changelog.
