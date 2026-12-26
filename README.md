# faultvet

**Find the error. Preview the search before it leaves your machine.**

Local-first JS/TS and Python error triage, through CLI or MCP. Faultvet strips ANSI escapes, scrubs local details and gathers upstream evidence through Exa. Evidence, not verdicts.

## Try it locally

Dry run shows the error signature, redactions and outbound queries. **No API key; no network calls.**

From this checkout, after `cargo build --release`:

```sh
cat tests/fixtures/node_missing.txt |
  ./target/release/faultvet diagnose --dry-run
```

```text
**Dry Run** — nothing was sent.

**1. Redacted**
- 1 local path

**2. Signature**
- language: JS/TS
- error code: `ERR_MODULE_NOT_FOUND`
- package: `zod`
- message: `Cannot find package 'zod'`

**3. Outbound queries**
A live run sends exactly these to api.exa.ai.
1. `[issues]` `GitHub issue pull request release zod ERR_MODULE_NOT_FOUND Cannot find package 'zod'`
   _github.com_
2. `[ecosystem]` `zod ERR_MODULE_NOT_FOUND Cannot find package 'zod'`
   _nextjs.org, vite.dev, bun.sh, nodejs.org, typescriptlang.org, stackoverflow.com_

_Privacy Audit: 0 network calls_
```

**No upstream diagnosis yet.** Live reports need `EXA_API_KEY`; without the key or `--dry-run`, `diagnose` exits nonzero before searching.

## Quick Start

Requires Rust 1.88+ and a C toolchain (`rustls` uses `ring`).

```sh
cargo build --release

# Capture stderr; preserve the child's exit code.
./target/release/faultvet run -- python3 -u -c 'raise RuntimeError("demo")'

# Replay the saved log locally.
./target/release/faultvet diagnose --stderr-file .faultvet-last.log --dry-run
```

Before a live search, inspect the dry-run output, set `EXA_API_KEY` and remove `--dry-run`. Search titles and quotes are untrusted third-party content.

## Use it from an agent

Serve MCP with `faultvet` or `faultvet mcp`. Generate a client config with:

```sh
./target/release/faultvet print-config --client cursor
```

`diagnose_error` accepts exactly one of `stderr` and `stderr_file`, plus optional `cwd`, `lang_hint`, `dry_run`, `max_tokens` and `deep`. Relative file paths resolve inside `cwd`. See the [MCP schema](docs/README-full.md#mcp-tool-contract).

## Files and privacy

- **No silent overwrites.** Failed `run` writes mode-0600 `.faultvet-last.log`, then fresh `.faultvet-last-N.log` files, and prints the actual path. Existing files, including explicit `--out`, stay untouched.
- Direct `diagnose` reads stdin (its last 256 KB) or `--stderr-file`; `run` captures stderr only.
- **Scrubbing is best-effort, not a confidentiality guarantee.** Inspect dry-run output before live-searching sensitive logs.

## Search behavior

Default: one GitHub query, then an ecosystem query if the first evidence is not `STRONG`.

`--deep` runs the issues, changes and ecosystem lanes concurrently (at most three calls). Local-only signatures make zero calls. Failed searches leave upstream status **unknown**, not `NONE`.

## Manual and tests

[Manual](docs/README-full.md) · [Benchmark boundaries](docs/BENCHMARK.md) · [Agent skill](skills/faultvet/SKILL.md) · [ANSI fixtures](tests/fixtures/real/README.md)

Benchmark results are historical, not a current performance claim. Faultvet is not an agent: no `init`, automatic dependency installation or automatic fixes.

```sh
cargo test --offline --all-targets
```
