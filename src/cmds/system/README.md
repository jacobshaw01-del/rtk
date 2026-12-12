# System and Generic Utilities

> Part of [`src/cmds/`](../README.md) — see also [docs/contributing/TECHNICAL.md](../../../docs/contributing/TECHNICAL.md)

## Specifics

- `read.rs` uses `core/filter` for language-aware code stripping (FilterLevel: none/minimal/aggressive)
- `search.rs` backs both `rtk grep` and `rtk rg`: it runs the invoked engine (never substituting one for the other) and groups its output, reading `core/config` for `limits.grep_max_results` and `limits.grep_max_per_file`. Format-altering flags (`-c`, `-l`, `-L`, `-o`, `-Z`) bypass RTK filtering and run raw, except a bare file list (`-l`, `-L`, `--files` with no other shape flag), whose shared directory prefix is folded into a `<prefix> (N files)` header under the `never_worse` guard.
- `ctest_cmd.rs` takes the run total from the first result line (covering `--stop-on-failure`, disabled tests, and forwarded suites) and validates both result lines and the summary against it, deduplicates retries by test number+name, folds wrapped result lines until their terminator, falls back to the raw `FAILED:` trailer for unparsed failures, keeps the error trailer behind an empty run, labels and caps failure details with tee recovery, and attributes diagnostics safely under `-j`; explicit verbose/show-only/help/version flags and dashboard modes bypass filtering, except `-T Test`, which prints ordinary test output and stays filtered.
- `local_llm.rs` (`rtk smart`) uses `core/filter` for heuristic file summarization
- `format_cmd.rs` is a cross-ecosystem dispatcher: auto-detects and routes to `prettier_cmd` or `ruff_cmd` (black is handled inline, not as a separate module)
- `summary.rs` executes argv directly before summarizing output. Shell-specific syntax requires `--shell <name> '<script>'`; it never guesses from `$SHELL`.

## Cross-command

- `format_cmd` routes to `cmds/js/prettier_cmd` and `cmds/python/ruff_cmd`

## iOS Simulator app inventories (macOS)

`rtk xcrun simctl listapps booted` (or a device UDID) keeps every app entry and
its application type, bundle identifier, display/bundle name, version, path,
and SDK fields when present. It removes repeated container metadata and flags
while retaining the native OpenStep property-list format, string escaping, and
full paths. No app list is truncated.

The hook automatically rewrites plain `xcrun simctl listapps ...` commands.
Pipelines are excluded because downstream commands may consume omitted fields.
Explicit options, `simctl list devices`, `simctl list runtimes`, and other xcrun
tools/subcommands use native passthrough, including stdin, stderr, and exit status.
Unknown or incomplete inventory formats fall back to the complete raw output.

Use `rtk proxy xcrun simctl listapps booted` for all app metadata. Existing tee
recovery settings also apply to filtered inventories. Xcode is needed to run
simctl; fixture-based filter tests run without Xcode.

## Evidence and repeated reads

Use `rtk read --range 41:85 -- 'src/file name.rs'` for one regular file. Both
endpoints are inclusive and start at 1. The output preserves original bytes,
including CRLF and the absence of a final newline. Do not combine a range or
reuse with line numbering, filtering, head, tail or maximum-line options.

Add `--reuse` only when checking text already available to the same agent.
A matching read prints a short reminder with an exact read command. For a
pipeline, quotation or a fresh context, omit `--reuse`. RTK cannot know
whether a client truncated or discarded a previous response.

The first non-empty value of `RTK_READ_SCOPE`, `CODEX_THREAD_ID`,
`CODEX_SESSION_ID` or `CLAUDE_CODE_SESSION_ID` scopes a read. Use a unique
`RTK_READ_SCOPE` per task if a session spans tasks. RTK checks the working
directory, canonical file, range and SHA-256 of the entire stream, including
changes outside the selected lines. A plain range stops after the selected
lines. A reuse check reads through EOF.

Only UTF-8 windows without NUL bytes from 1,024 to 12,000 bytes qualify by
default. Disabled or unavailable SQLite recovery, missing scope or invalid
configuration gives the requested text. The optional read_receipts table
holds only two hashes and a timestamp per record. A hit is valid for ten
minutes after RTK wrote the original bytes to stdout. Hits do not extend
that time. New records prune expired rows and keep the latest 512.

### Optional local settings

```toml
[agent]
exact_pipelines = true
use_codex_default = false

[agent.models."example-model"]
grep_max_results = 300
grep_max_per_file = 50
reuse_min_bytes = 768
```

Inspect the effective settings with `rtk config profile`. The first non-empty
value of `RTK_MODEL`, `CODEX_MODEL` or `CLAUDE_CODE_MODEL` selects an exact
name. With `use_codex_default` enabled in a Codex thread, the last fallback is
the top-level model from the local Codex config. That default may differ from
a turn override. Unknown names inherit the normal limits. The minimum reuse
threshold is 256 bytes. These settings only affect terminal output.

With `exact_pipelines` enabled, a rewrite hook keeps simple list inputs exact
before head, tail, wc, sort, uniq, awk, jq, sed or cut. For example, the hook
can change `rtk rg -n term file | tail -1` to
`rtk run rg -n term file | tail -1`. Native lists stay native. The rule is
limited to rg, grep, ls, selected read-only Git forms and simple find
expressions. A redirect, mixed stderr, unknown consumer or RTK-specific
option can put a pipeline outside that rule. Without a hook, use native
count flags or explicitly run the native producer with `rtk run`.
