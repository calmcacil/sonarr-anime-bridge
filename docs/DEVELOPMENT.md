# Development

Install [mise](https://mise.jdx.dev/installing-mise.html) and GNU Make. Review `mise.toml`, then run `mise trust mise.toml` and `mise install` from the repository root. The file pins Go, Python, ShellCheck and GitHub CLI.

## Commands

| Command | Checks |
| --- | --- |
| `mise run check` | Formatting, modules, vet, lint, Linux builds, vulnerabilities, workflows, shell scripts, Python tooling checks, and documentation links. |
| `mise run check-images` | The source gate plus image builds, native version validation, and the build-context audit. |
| `mise run regression` | Release/working comparison with identical captured inputs. |
| `mise run docs` | Local documentation link validation. |

Docker with Buildx is needed for image checks, not the source gate. See [preflight](PREFLIGHT_TEST.md) for native replay. Preserve ignored benchmark evidence when switching worktrees.

## Dependency updates

Dependabot bundles Go modules, Docker base images, workflow actions and the nested Go setup action in one weekly PR. Security updates run separately. The Makefile pins Go-based validation tools separately.

When Dependabot changes the Go builder version, check out its PR branch and run `python3 scripts/tool_pins.py sync-go` from the repository root (Python 3.11+). Review and commit `go.mod` and `mise.toml` on that branch so local development, CI and Docker use the same Go version.

Dependabot cannot edit `mise.toml`. Each Monday the read-only [Tool updates workflow](../.github/workflows/tool-updates.yml) checks Python, ShellCheck and GitHub CLI for stable releases at least seven days old. If updates exist, review the diff in the run summary, download the `mise-pins` artifact and apply `git apply /path/to/mise.patch` on the weekly dependency branch when available. Review the pins and run `mise install` before opening a PR. To generate the same patch locally, run `python3 scripts/tool_pins.py patch > mise.patch`.
