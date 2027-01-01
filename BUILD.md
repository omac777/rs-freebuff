# Build and test

Run all commands from the `rs-freebuff/` directory. Use nightly Rust.

## Commands

```
cargo +nightly build
cargo +nightly clippy --all-targets -- -D warnings
cargo +nightly test --no-run
```

If `cargo` is not on `PATH`, use the local path:

```
/var/home/cissy/.cargo/bin/cargo +nightly build
```

## What each check does

- `build`: compiles the library and binary.
- `clippy --all-targets -- -D warnings`: lints all targets and fails on any
  warning.
- `test --no-run`: compiles unit tests without running them.

## Test policy

Do not run the tests or the binary. Tests are compiled only. Running the CLI
or tests that touch network services is against the terms of service.

## Git flow

Push the `rs-freebuff/` submodule first. Then commit the submodule pointer in
the workspace root and push that too. Use the toolbox for git operations:

```
TB="toolbox run -c fedora-toolbox-45 --"
$TB git -C rs-freebuff push origin master
$TB git push origin master
```

## Expected result

All three commands exit with status 0 and no warnings. `STATE.md` records the
last passed checks for each slice.
