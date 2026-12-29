# Measurements and acceptance status

The current v0.1 implementation has been tested locally, without live Exa
searches. It is **not an overall pass against every target in
[the execution specification](../bench/SPEC-v0.1-final.md)**. In particular,
the default `rustls`/`ring` dependency still needs a C toolchain, and the
specified ≥70% reduction is not met.

## Reproduce the checks

Run these from the repository root. They need no API key and make no external
network connections:

```sh
cargo test --offline --all-targets
cargo clippy --offline --all-targets -- -D warnings
FAULTVET_EVIDENCE_DIR="$PWD/bench/final-measurements" cargo test --offline --test network_mock
bun bench/ab-test.ts --offline
bun bench/ab-test.ts --replay bench/results/2026-12-24T06-45-48-776Z
cargo build --release --bin faultvet --example bench_rank
bun bench/ab-4lane.ts --replay bench/results/2026-12-24T06-45-48-776Z --save bench/final-measurements/four-lane-replay.md
bun bench/ab-4lane.ts --offline --save bench/final-measurements/offline-smoke.md
bun bench/measure-gates.ts
```

The original `ab-test.ts` and frozen fixture harness were not changed. The
formatting check reports the frozen fixture's missing final newline; do not
format that file.

## Current local evidence

- All offline unit and integration tests passed, including MCP/file capture,
  bounded command execution, local-only calls without an Exa key, adaptive and
  deep routing, and real ANSI/privacy regressions. Strict Clippy passed.
- The actual reqwest transport made exactly one request to a loopback 429
  server, then exited 1 with an actionable message and zero retries even with
  `Retry-After: 0`. See [request](../bench/final-measurements/429-request.txt),
  [stderr](../bench/final-measurements/429-stderr.txt), and
  [result metadata](../bench/final-measurements/429-result.json). The key is a
  test-only string. These network tests never contact `api.exa.ai`.
- Ten offline smoke inputs produced **0 known PII markers** in the faultvet
  planned query proxies, versus 42 in the raw-text proxies. This examines known
  planted patterns in the text intended for the search provider; it is not
  proof that all private information is removed. No upstream recall or latency
  was measured. See [offline audit](../bench/final-measurements/offline-smoke.md).
- Eleven real ANSI-enabled logs distilled to coherent headlines and passed the
  audited entropy cases. The isolated gate caught an unrecognized
  high-entropy assignment value; camelCase, PascalCase and a scoped package
  had zero high-entropy hits. These are limited regression cases, not a
  statistical entropy-recall measurement. See [gate measurements](../bench/final-measurements/gates.md).

## Reproduction experiment

[`bench/repro/`](../bench/repro/BENCHMARK.md) tests whether a model can turn a
log into a script that raises the same error. It is separate from the v0.1
targets on this page and is not part of the CLI.

## Saved responses and unmet targets

`ab-test.ts` and the four-lane harness consume the 16-case archive captured on
2026-12-24, but they do not replace a live comparison to the new adaptive query:

- **Four-lane replay:** adaptive is approximated with the union of saved A
  issue/change results. Its estimated average stored-dataset cost is **1.88**
  and archived-result Hit@3 is **6/12**. Deep has estimated average cost
  **2.63** and Hit@3 **4/12**. Adaptive restraint is 3/4 local controls.
  These do not establish live recall, query quality, latency, or that deep is
  worse. See [provenance and per-case results](../bench/final-measurements/four-lane-replay.md).
- **Overlap/strong-evidence gate:** with current tokenization and identical
  hits, retired STRONG=148 versus current explicit STRONG=156, a **−5.4%
  reduction**, so the **≥70% target is NOT met**. The retired predicate is
  reconstructed with current tokenization, not run in a historical checkout.
  This is distinct from a previous token-overlap diagnostic; neither should be
  described as a passed acceptance gate. See [identical-hit measurement](../bench/final-measurements/gates.md#retired-versus-current-strong-predicates-current-tokenization).
- **Live adaptive comparison:** not performed. The offline PII audit and
  saved-response estimates must not be presented as a live accuracy win.
- **Pure-Rust dependency target:** the final executable links no OpenSSL or
  other external TLS library, but `cargo tree --target all --invert cc`
  confirms `faultvet → reqwest/rustls → ring → cc [build-dependencies]`.
  A C compiler is still required; the zero-C-toolchain goal is not met.
- **Linux x86_64 binary size:** **4,384,456 bytes**, stripped. This single-build
  measurement meets the under-10-MB target. musl, macOS and current Windows
  portability were not verified here.

The gates also examine all five release URLs in the 96 saved response files,
with unit checks for version comparison. The archive did not capture installed
versions, so this cannot validate a release-delta claim for those cases.

## Historical live finding, not the adaptive search measured above

The earlier three-lane live run sent 57 planted strings in raw queries versus
1 in faultvet queries. Of 12 upstream cases, the known page appeared in Exa's
top five for 5 raw and 6 faultvet cases; faultvet's ranking had 6 raw and 5
faultvet cases. Four local controls had zero false STRONG results. Median local
processing was 0.02 ms raw versus 35.2 ms for three-lane faultvet.

That run predates adaptive routing and its changed query. One run, twelve
upstream cases, and opposing rank directions do not establish an accuracy
improvement. All 12 upstream cases produced STRONG even when the known page was
missing, so STRONG was not evidence that the answer had been found. The input
logs were short, synthetic and uncoloured; network latency and output tokens
were not measured.

See the [saved archive](../bench/results/2026-12-24T06-45-48-776Z/run.json) and
[original replay](../bench/final-measurements/replay.md). Re-running ranking
today may update its scores because the current rules rescore historical
responses; those updates do not become new live-search measurements.
