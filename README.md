# rs-freebuff

Rust rewrite of the Freebuff CLI, with full original capability and no other
language runtime. Linux and macOS/Unix only.

## Progress dashboard

Updated: 2027-01-02 (slice 114)

| Measure | Current |
| --- | --- |
| Rust source files | 443 |
| Rust source lines | 156673 |
| Reference non-test TypeScript files | 1,580 |
| Reference non-test TypeScript lines | 318,510 |
| Rough line coverage | about 45% |
| Completed slices | 114 |

The percentage is an estimate. Rust files do not map one-to-one to reference
files, and the line count includes embedded prompts and tests.

Done: local tools, prompt layer, compaction, step runner, agent loop, client
tool bridge, MCP client, bundled base3/base2/subagent templates, model catalog
and stores, Freebucks pools and session layer, session response helpers,
relaunch recovery, premium reset, hours display, chat admission, session
store, poll backoff, display formatters, streak line, wordmark.

Remaining: local `.agents` TypeScript loading, native base2 `handleSteps`
execution, terminal UI and hooks, theme and keyboard layers, slash commands,
history and resume, sponsored runs, analytics and telemetry.

## Upstream reference

This rewrite is based on the Freebuff TypeScript sources in a separate local
snapshot, not committed here.

- Reference commit: `557551eebfd37cf835771e5cf392fe6c9bed65ed`
- Reference date: 2026-12-30
- Reference subject: "Sync public snapshot from freebuff-private"
- Reference path (local only): `../freebuff-src/freebuff`

The snapshot is the source of truth for behavior, prompts, tool schemas and
messages. When the reference changes, update this section with the new commit
hash.

## Build and checks

Use nightly Rust:

```
cargo +nightly build
cargo +nightly clippy --all-targets -- -D warnings
cargo +nightly test --no-run
```

Do not run the binary. Running it against Freebuff services is against the
terms of service.

## Documentation

- `USAGE.md`: usage, capabilities, safety rules.
- `BUILD.md`: build, lint, test, and git flow.
- `../STATE.md`: full slice log and gaps.
