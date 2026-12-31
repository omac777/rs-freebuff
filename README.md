# rs-freebuff

Rust rewrite of the Freebuff CLI, with full original capability and no other
language runtime.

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
