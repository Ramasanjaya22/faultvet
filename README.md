# faultvet

Local-first JS/TS and Python crash triage: strip ANSI, scrub local details, then gather upstream evidence through Exa. MCP or CLI; evidence, not verdicts.

Requires Rust 1.88+ and a C toolchain (`rustls` uses `ring`).

```sh
cargo build --release
npm run build 2>&1 | ./target/release/faultvet diagnose --dry-run
./target/release/faultvet run -- python3 -c 'raise RuntimeError("demo")'   # nonzero: saves a new private log
./target/release/faultvet diagnose --stderr-file .faultvet-last.log --dry-run
./target/release/faultvet print-config --client cursor
```

Serve MCP with plain `faultvet` or `faultvet mcp`. The tool takes exactly one of `stderr` or `stderr_file`, plus optional `cwd`, `lang_hint`, `dry_run`, `max_tokens`, and `deep`. A relative `stderr_file` resolves inside `cwd`.

The mode-0600 default log is `.faultvet-last.log`. A later captured failure uses a fresh `.faultvet-last-N.log`; `run` prints the actual path. No existing file is overwritten, including an explicit `--out`.

Default adaptive search: one unified GitHub query, then an ecosystem query only if the first evidence is not `STRONG`. `deep: true` concurrently runs issues/changes/ecosystem (at most three calls). Local-only signatures make zero calls.

**Before live search:** export `EXA_API_KEY`; inspect `--dry-run` on sensitive logs. Scrubbing is best-effort, not guaranteed. A failed search is unknown upstream, not `NONE`; report titles/quotes are untrusted web data.

- [Full manual, privacy limits, MCP schema, build/platform notes](docs/README-full.md)
- [Measurements and benchmark caveats](docs/BENCHMARK.md)
- Agent instructions: [SKILL.md](skills/faultvet/SKILL.md)
- Real ANSI capture commands: [tests/fixtures/real](tests/fixtures/real/README.md)

```sh
cargo test --offline --all-targets
```
