# CLI reference

Run `cadastrum [OPTIONS] COMMAND [ARGS]`. Use `cadastrum --help` to list
commands or `cadastrum COMMAND --help` for the arguments of one command.

## Global options

| Option | Effect |
| --- | --- |
| `-o FORMAT`, `--output FORMAT` | Select `table` (default) or `json`. Place this option before or after the command. |
| `-h`, `--help` | Show help and exit. |
| `-V`, `--version` | Print the program version and exit. Use this at the top level. |

With `-o json`, every non-daemon command emits its successful result as JSON
on standard output except `completions`, which always writes a shell script.
The `serve` daemon has no result document. Errors and diagnostic logs go to
standard error.

## Commands

Use `-c PATH` or `--config PATH` to select the [TOML configuration](configuration.md)
where the command accepts one. A dash in the Config column means the command
does not read a configuration file. Brackets indicate optional arguments.

| Command and arguments | Config | Effect |
| --- | --- | --- |
| `serve [--migrate[=true\|false]]` | Required | Start the HTTP or HTTPS server and schedule pull syncs. Migrations run at startup by default. Use `--migrate=false` to skip them. |
| `migrate` | Required | Apply PostgreSQL migrations for the `cadastrum` schema and `catalog_v1` views, then exit. |
| `sync [--source NAME]` | Required | Apply migrations, fetch enabled pull sources once and reconcile accepted imports. The filter limits fetching to one source. |
| `prune [--dry-run]` | Required | Delete expired snapshot history and `entity_change` rows as [`[retention]`](configuration.md#retention) defines. `--dry-run` counts what a run would remove and changes nothing. Does not apply migrations. |
| `push --source NAME --file PATH [--server URL] [--token-file PATH]` | — | Send a canonical `Import` JSON document to `POST /api/v1/ingest/{source}`. Use `--file -` for standard input. Supply a server and an ingester token as described below. |
| `check-config [--resolve-secrets]` | Required | Validate the file offline. The flag also checks database, token and source secret references, including disabled sources. |
| `explain SOURCE=PATH [SOURCE=PATH ...]` | Optional | Merge local `Import` JSON files offline. Omitting the configuration selects the default model. An empty precedence list gives earlier inputs priority. |
| `export-enrichment --bundle NAME [--out PATH]` | Required | Compile a named bundle from the active snapshot. `--out` overrides the configured output path. With neither path, write to standard output. |
| `commands [--json]` | — | List command names, effects and descriptions. Either `--json` or `-o json` selects JSON. |
| `completions SHELL` | — | Write a completion script for `bash`, `elvish`, `fish`, `powershell` or `zsh`. |

When exporting to a file, JSON output reports the path, entry count, checksum
and whether the file changed. When exporting to standard output, `-o json`
wraps CSV text in a JSON object under `content` and passes JSON v1 through
unchanged.

`prune` reports `entity_changes` and `snapshots` as deleted rows.
`snapshot_archives` counts snapshots that keep their row but release their
stored archive. `-o json` prints
`{"dry_run": true, "entity_changes": 4, "snapshots": 3, "snapshot_archives": 1}`
as an indented object.

## Environment variables and precedence

| Variable | How Cadastrum selects the value |
| --- | --- |
| `CADASTRUM_CONFIG` | Supplies the configuration path unless `-c` or `--config` is set. |
| `CADASTRUM_SERVER` | Supplies the base URL for `push` unless `--server URL` is set. One of the two is required. |
| `CADASTRUM_TOKEN_FILE` | For `push`, `--token-file PATH` wins. Otherwise a nonempty variable selects the token file. |
| `CADASTRUM_TOKEN` | If no token file was selected, `push` uses this nonempty value as supplied. If it is empty or absent, the request goes out without a bearer token. |
| `CADASTRUM_OCI_TOKEN` | Optional bearer token for OCI publication when `serve` or `sync` activates a snapshot. There is no fallback to the push credentials. |

`push` trims whitespace from token files. A selected file takes precedence
even if its trimmed contents are empty. A read error stops `push` without
trying another credential.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Command completed. Check the reconciliation outcome before assuming a new snapshot is active. |
| `1` | Operational failure, such as a database, server, network, import read or output write error. Includes unsuccessful HTTP responses from `push` other than 409 and 422. |
| `2` | Invalid command usage, including an `explain` input missing the `=` separator. |
| `3` | Configuration or secret error (including unreadable configuration or token files), invalid import JSON, offline merge error, unknown bundle, missing active snapshot during export, bundle compilation error, or HTTP 409 or 422 from `push`. |

A connector fetch failure produces a warning and `sync` continues. Its result
can be `activated`, `unchanged` or `rejected` even with exit code `0`.
For `push`, inspect both `import` and `merge` in the JSON response.
