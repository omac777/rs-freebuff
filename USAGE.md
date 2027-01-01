# Usage

`rs-freebuff` is a Rust rewrite of the Freebuff CLI. It targets Linux and
macOS/Unix only.

## Important safety rule

Do not run `rs-freebuff` or Freebuff against Freebuff services. That is against
the terms of service. Build, lint, and compile tests only.

## Requirements

- Nightly Rust toolchain, used through `cargo +nightly`.
- Unix-like system: Linux or macOS.
- No Node, Bun, or npm runtime is needed to build the project.

## Configuration

The CLI uses the same style of config directory as the original. Settings,
model picks, MCP configuration, and session files resolve from the user config
directory. Local `mcp.json` servers merge into the bundled MCP roots.

## Capabilities

The rewrite keeps the original capability slices as they land:

- Local tools: `read_files`, `list_directory`, `glob`, `code_search`,
  `write_file`, `str_replace`, `apply_patch`, `run_terminal_command`.
- Web and image tools: `web_search`, `read_docs`, `generate_image`,
  `gravity_index`, `read_url`, `skill`.
- Session tools: todos, subgoals, messages, output, `ask_user`, plans.
- Agent loop, prompt layer, compaction, MCP client (stdio, HTTP, SSE).
- Freebuff session layer: model catalog, Freebuff pools, session wire calls,
  session store, relaunch recovery, premium reset time.

## Command overview

The CLI entry point handles login, install, launcher, update, doctor, import,
and session setup. See `STATE.md` for the exact ported slices and the current
gaps before relying on any command.

## Tools

Local file tools respect the project ignore rules. `run_terminal_command`
supports background commands with log files. `read_url` applies a private
address policy and response size limit.

## Limits

Nothing in this rewrite has been run against Freebuff services. Runtime
behavior is unverified by policy. Tests are compiled with `cargo test
--no-run` and not executed.

## Related documents

- `README.md` in the workspace root: progress dashboard.
- `BUILD.md`: build and test commands.
- `STATE.md` in the workspace root: detailed slice history and gaps.
