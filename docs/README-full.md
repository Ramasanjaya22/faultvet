<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.svg">
  <img alt="faultvet: stderr is scrubbed and distilled on your machine; one or two adaptive searches (or three deep searches) go to api.exa.ai" src="docs/assets/banner-light.svg">
</picture>

# faultvet

A stateless MCP server and Agent Skill, written in Rust, that strips ANSI codes,
scrubs local paths and common secrets from terminal `stderr`, and looks up
whether a JS/TS or Python failure is a known upstream bug before a coding agent
edits local code.

The scrubbing is pattern matching. It does not catch everything: read
[What still gets through](#what-still-gets-through) before you point it at
sensitive logs.

## Problem

When a build, bundler or runtime fails, coding agents usually fall into one of
two failure modes:

1. **Guessing from stale weights:** the agent spends turns patching local code
   for an upstream regression or breaking change that a recent release already
   fixed.
2. **Leaking raw logs to generic search:** piping raw `stderr` into a web search
   tool sends local paths, user names, private IPs and tokens, while ANSI codes
   and stack noise make the search worse.

`faultvet` sits in front of live search as a deterministic local filter and a
structured evidence gatherer.

## Architecture and data flow

Each diagnosis runs one in-memory pipeline and writes nothing to disk. The
optional `run` wrapper creates a bounded failure log, described below:

1. **Bounded capture:** reads up to the last 256 KB of `stderr`.
2. **ANSI normalization:** strips escape sequences and settles `\r` progress
   overwrites.
3. **Local scrubbing:** replaces home and project paths, user names, private IPs,
   internal, cloud-bucket and app host names, hex pointers, UUIDs, timestamps, process IDs, email
   addresses and common secret formats (`Bearer`, `sk-`, `ghp_`, `exa_`, `AKIA`,
   credentials in URLs).
4. **Signature distillation:** extracts the error code, a normalized headline and
   up to two third-party packages from `node_modules/` or `site-packages/`, and
   looks up versions for those packages only. Local-only signatures stop here.
5. **Adaptive searches and an evidence dossier:** asks GitHub for issues, PRs and releases in one request, then asks the ecosystem only if needed (0, 1 or 2 calls). Opt-in `--deep` runs separate issue, change and ecosystem requests concurrently. Removes duplicates and comment noise (`+1`,
   `same here`, `bump`), and keeps the report within a token budget
   (default 1200).

## Design decisions

### Adaptive 1→2 versus opt-in three-lane search

One broad web search for an error message mixes old forum posts, open
complaints and guesses. By default faultvet sends one surgical unified GitHub issue/PR/release query, then the ecosystem query only when the
first evidence is not `STRONG` (0, 1 or 2 calls). Explicit deep mode uses three lanes, each with an 8 second timeout.
A failed lane is reported; the others still count. The bundled saved responses predate the adaptive
query and cannot measure its live search quality; offline gates do not claim otherwise.

| Lane        | Mode | Searches                                    |
| ----------- | ---- | ------------------------------------------- |
| `issues`    | Adaptive first lane | Unified GitHub issues, PRs and releases |
| `issues`    | Deep | Issues and discussions on `github.com`      |
| `changes`   | Deep | PRs, releases and changelogs on `github.com` |
| `ecosystem` | Adaptive escalation, or deep | JS/TS: `nextjs.org`, `vite.dev`, `bun.sh`, `nodejs.org`, `typescriptlang.org`, `stackoverflow.com`. Python: `discuss.python.org`, `docs.python.org`, `pypi.org`, `stackoverflow.com` |

Search sits behind a `SearchProvider` trait, so another backend can be added
without touching the scrubber, the distillers or the MCP layer. Exa is the
default because its highlights return short passages that match the query, so
faultvet needs no HTML scraper or headless browser. It asks for
`contents.highlights.maxCharacters = 600`; Exa has deprecated `numSentences` and
ignores `highlightsPerUrl`.

### Why no cache

Upstream status changes daily: an issue that was open yesterday may be fixed
today. With no cache there are no stale hits, no false matches between similar
errors, and no search data left on disk.

### Why evidence and not verdicts

When the error message links to a GitHub issue, pull request, discussion or
release, that page is listed first, or named on its own line if the search did
not return it. The link is read locally and never sent. Links elsewhere in the
log are ignored.

faultvet does not declare a bug fixed upstream and does not prescribe upgrades.
It reports a signal, source tiers (`[RELEASE]`, `[PR]`, `[ISSUE]`, `[DOCS]`,
`[FORUM]`, `[PAGE]`), publication dates and short scrubbed quotes. The calling
model judges them against the local code.

| Signal   | Meaning                                                                |
| -------- | ---------------------------------------------------------------------- |
| `STRONG` | A release, pull request or issue names the main package and matches the error code or message. With no package in the log, it must match both a specific code and the message. A page the error message itself links to also counts. It means "a matching page exists", not "the bug is upstream": user mistakes have such pages too. |
| `WEAK`   | Related pages only.                                                    |
| `NONE`   | No relevant hit, or a local-only short circuit. Debug locally. |

## Quick start

Installing from Claude Code, Codex or OpenCode? Use the
[install guide for AI agents](AGENT-INSTALL.md) with copy-paste commands, MCP
config paths and verification steps.

### 1. Build

Prebuilt archives for Linux x64/arm64 (glibc and musl), macOS x64/arm64 and
Windows x64 are attached to [GitHub Releases](https://github.com/Ramasanjaya22/faultvet/releases),
with `SHA256SUMS`. The release workflow also assembles the `faultvet` npm launcher
and per-platform packages under `npm/faultvet`; `npm publish` runs when the
`NPM_TOKEN` repository secret is present.

You need Rust 1.88 or newer and a C compiler. faultvet's own code has no FFI and
does not use OpenSSL, but its TLS library (`rustls` with the `ring` provider)
compiles C and assembly.

```bash
git clone https://github.com/Ramasanjaya22/faultvet.git
cd faultvet
cargo build --release
```

The binary is `./target/release/faultvet`: under 10 MB on Linux x86_64, stripped,
and linked against the system's glibc. See [current build evidence](BENCHMARK.md).
The crate is not published.

| Platform                | Status                                                        |
| ----------------------- | ------------------------------------------------------------- |
| Linux x86_64 (glibc)    | Built and tested                                              |
| Windows x86_64 (`-gnu`) | An earlier revision cross-built and passed its tests under Wine; not run on Windows |
| Linux musl              | Not verified                                                  |
| macOS                   | Not verified                                                  |

### 2. Configure your MCP client

`faultvet` with no subcommand serves MCP on stdio. `print-config` prints a
snippet with this executable's path. It writes no file and never reads your key
into the output.

```bash
./target/release/faultvet print-config --client cursor    # or claude, opencode, generic
```

| Client     | File                                                  | Key reference         | Documentation |
| ---------- | ----------------------------------------------------- | --------------------- | ------------- |
| `cursor`   | `.cursor/mcp.json` or `~/.cursor/mcp.json`            | `${env:EXA_API_KEY}`  | [Cursor MCP](https://cursor.com/docs/context/mcp) |
| `claude`   | `.mcp.json` in the project root                       | `${EXA_API_KEY:-}`    | [Claude Code MCP](https://code.claude.com/docs/en/mcp) |
| `opencode` | `opencode.json` or `~/.config/opencode/opencode.json` | `{env:EXA_API_KEY}`   | [OpenCode MCP](https://opencode.ai/v1/docs/mcp-servers/) |

The `generic` snippet, the default, has a placeholder to replace with your key:

```json
{
  "mcpServers": {
    "faultvet": {
      "command": "/absolute/path/to/faultvet",
      "args": ["mcp"],
      "env": { "EXA_API_KEY": "<your-exa-api-key>" }
    }
  }
}
```

A live upstream search needs `EXA_API_KEY`. Local-only signatures return in live mode without it, with zero searches. Adaptive diagnosis otherwise sends one or two Exa requests; `--deep` sends up to three. Exa bills these requests.

### 3. Install the bundled Agent Skill

Without a trigger rule, coding agents rarely call a diagnostic tool on their own.
Export the embedded skill into your project:

```bash
mkdir -p .agents/skills/faultvet
./target/release/faultvet print-skill > .agents/skills/faultvet/SKILL.md
```

For Claude Code, use `.claude/skills/faultvet/SKILL.md`.

### 4. Check the setup

```bash
./target/release/faultvet doctor
```

It reports whether `EXA_API_KEY` is set (never its value), how long the local
pipeline takes, and whether the skill is in `.agents`, `.claude` or `.cursor`
under the current directory (`--cwd` to name another). It changes nothing and
makes no network calls.

### 5. Keep the log local with `run`

`faultvet run [--out <path>] -- <cmd> [args...]` executes the command directly,
not through a shell. It forwards both streams while retaining a bounded stderr
tail locally. On nonzero exit, stderr is saved; stdout is the fallback when
stderr is empty. The child exit status is preserved.

```bash
./target/release/faultvet run -- python3 -c 'raise RuntimeError("demo")'
```

The output defaults to a new mode-0600 `.faultvet-last.log` (up to 256 KB). It
never overwrites an existing file. If that default path already exists, the
next failure uses a fresh `.faultvet-last-N.log`; the diagnostic pointer prints
the actual path. An explicit `--out` path must still be unused. Successful
children create no log.

Ctrl-C and `SIGTERM` stop the child, and the log is still saved. A second signal
a second or more later stops waiting for a child that ignores the first.

If the last 256 KB are a single line, as minified bundles can print, the first
4 KB of that window and the word they end in are dropped, because the cut may
have separated a secret from its label.

Call `diagnose_error` with the `stderr_file` printed by `run` and your `cwd`
(relative file paths resolve inside `cwd`), or inspect the file with the CLI:

```bash
./target/release/faultvet diagnose --stderr-file .faultvet-last.log --dry-run
```

Passing `--stderr-file` avoids having the model copy the raw log into a tool
call. Inline MCP `stderr` has already traversed the LLM client. Prefer the wrapper
and a file path for long or sensitive logs. Captures are regular files only:
directories, FIFOs and symlinks are rejected.

### 6. See what would be sent

```bash
./target/release/faultvet diagnose --dry-run --cwd . < tests/fixtures/node_missing.txt
```

A dry run sends nothing. For this input, with a made-up path, key and address:

```text
Error: Cannot find module '../lightningcss.linux-x64-gnu.node'
Require stack:
- /home/sample/shop-app/node_modules/lightningcss/node/index.js
auth: Bearer sk-sample0000000000000000 from 10.0.0.7
```

it prints:

```text
faultvet dry run: nothing was sent
removed  2 local paths, 1 secret, 1 IP address
error    MODULE_NOT_FOUND in lightningcss (JS/TS)
         Cannot find module 'lightningcss.linux-x64-gnu.node'

A live run sends exactly these to api.exa.ai:
1  issues     GitHub issue pull request release lightningcss MODULE_NOT_FOUND Cannot find module 'lightningcss.linux-x64-gnu.node'
              only on github.com
2  ecosystem  lightningcss MODULE_NOT_FOUND Cannot find module 'lightningcss.linux-x64-gnu.node'
              only on nextjs.org, vite.dev, bun.sh, nodejs.org, typescriptlang.org, stackoverflow.com

0 network calls
```

The `ecosystem` search runs only when the first evidence is not `STRONG`.
`--deep` plans three separate searches instead.

At a terminal the same report is wrapped to the window. The crash is a solid
block in the banner colour, and what was removed shows as holes in it. The strip
under the block is the verdict: blue for `STRONG`, yellow for `WEAK`, grey for
`NONE`, dark when nothing was searched. Every colour is also a written word, so
colour is never needed to read it. Pipes, agents and `NO_COLOR` get plain text; `--color
always|never` overrides that.

`diagnose` options: `--stderr-file <path>` or stdin, `--dry-run`, `--lang auto|ts|python`,
`--cwd <path>`, `--deep`, `--max-tokens <n>` (default 1200, at least 200), `--json`.

### `faultvet repro` (experimental)

Turns a private crash log into a small script that raises the same error with
invented data, so it can go into a public issue.

```bash
faultvet repro --stderr-file .faultvet-last.log --with numpy==2.0.0 --dry-run
faultvet repro --stderr-file .faultvet-last.log --with numpy==2.0.0 --fixed numpy==1.26.4
```

1. The log is scrubbed, then cut down to error lines, library frames and the
   runtime version. Application code and program output are dropped. `--dry-run`
   prints the exact prompt and sends nothing.
2. A model writes a script. The default is Nemotron 3.5 Super VL on Nebius Token
   Factory with `NEBIUS_API_KEY`. `FAULTVET_MODEL_URL` (and `FAULTVET_MODEL_KEY`)
   point to any other OpenAI-compatible endpoint; the Nebius key is never sent there.
3. The script runs in a Docker container with no network and exact package versions.
   Packages are downloaded outside it without running their install scripts.
4. faultvet, not the model, compares the error type, message and library file with
   the log. It asks again up to five times, then gives up and saves nothing.
5. With `--fixed`, the script must also run clean on the version that works.

It needs Docker, plus `uv` for Python or `npm` for Node. If the log names the
package, `--cwd <project>` finds its version and `--with` is not needed.

**Limits:** values inside the error message itself, such as a number or a name the
scrubber does not know, are sent. Packages that need an install script or have no
Linux wheel do not work. Read the script before sharing it.

### `faultvet shrink` (experimental)

Cuts a crashing Python file down to the lines that still raise the error, so the
file itself can go into a public issue. Nothing leaves the machine unless
`--model` is set.

```bash
faultvet shrink --file app.py --with pandas==2.2.0 --with finta==1.3 --fixed pandas==1.5.3 --check
faultvet shrink --file app.py --with pandas==2.2.0 --with finta==1.3 --fixed pandas==1.5.3 -o repro.py
```

1. The file runs once in the `repro` sandbox to get its error. `--check` stops here
   and says whether the regression holds: the same error with `--with`, and none
   with `--fixed`.
2. [treereduce](https://github.com/langston-barrett/treereduce) deletes and blanks
   parts of the syntax tree. Each candidate runs in the sandbox, and faultvet keeps
   it only when it still fails the same way and still runs clean once fixed.
3. The result goes through faultvet's scrubber and is checked once more. The
   report counts the tokens anywhere in the file that pass the entropy gate.
4. With `--model`, a model is asked for a shorter file through the `repro` loop.
   The sandbox keeps its answer only if the regression holds and the file is
   shorter and still scrubbed. The model sees only the already-shrunk, scrubbed file.
5. Every string and number literal left is swapped for a neutral one (`"a"`, `0`),
   all places a value is written at once. A swap is kept only when the sandbox
   still shows the same error type from the same library frame (the swapped value
   itself may differ in the message) and, with `--fixed`, a clean run once fixed.
   Passes repeat until no swap sticks. The report says how many literals were
   masked and lists the ones the error needs ("load-bearing"): review those
   before sharing. The headline only says the file is clean when the scrub, the
   entropy gate and this pass all leave nothing.
6. `--secret VALUE` or `--secrets-file PATH` (one value per line) names values
   that must not be in the result. One that is left is swapped for its shape
   (letters to `x`, digits to `0`) and checked in the sandbox; if the error needs
   it, the run fails and names where it came from, never the whole value.

It needs Docker and `uv`. Every try costs one or two container runs, so a
90-line file takes about ten minutes.

**Limits:** Python only. The reducer only deletes, so a call chain through your
own functions stays unless `--model` inlines it. Only literals are masked: a
private value in a name or a comment stays unless you name it with `--secret`.
A load-bearing literal stays in the file; read the ones the report lists.

## MCP tool contract

faultvet exposes one tool, to keep the schema in the agent's context small.

**Tool:** `diagnose_error`

| Argument     | Type                   | Required | Default | Description |
| :----------- | :--------------------- | :------: | :------ | :---------- |
| `stderr`     | `string`               | Exactly one input | | Raw terminal error output; the last 256 KB are used. |
| `stderr_file` | `string`            | Exactly one input | | Preferred: read the last 256 KB of a local regular file. |
| `cwd`        | `string`               |    No    |         | Project directory, for the versions of the packages the error names. |
| `lang_hint`  | `auto \| ts \| python` |    No    | `auto`  | Language override. |
| `max_tokens` | `integer`              |    No    | `1200`  | Report budget, estimated as characters / 4. |
| `deep`       | `boolean`              |    No    | `false` | Run separate issue, change and ecosystem searches concurrently instead of adaptive 1→2 search. |
| `dry_run`    | `boolean`              |    No    | `false` | Return the scrubbed signature and the planned queries, with no network calls. |

Unknown arguments and wrong types are rejected, so a mistyped `dry_run` cannot
start a live search. Schema violations, including conflicting inputs, return
JSON-RPC `-32602`. Empty input and unreadable or invalid `stderr_file` values
return MCP tool results with `isError: true`. Any echoed filename is scrubbed.
Local-only diagnoses succeed without an Exa key; they do not instantiate a
search provider.

The layout of a deep live-report illustration (placeholders, not a recorded
search):

```text
upstream STRONG: 2 matching pages from 2 searches
error    UnpicklingError in torch@2.6.0 (Python)
         Weights only load failed
removed  2 local paths, 1 secret

A matching page exists. The cause can still be local: compare before changing code or versions.

1  RELEASE  <release title>
            <url>  <date>
            <untrusted_web_evidence source="<url>"><one line from the release notes></untrusted_web_evidence>

2  ISSUE    <issue title>
            <url>
            <untrusted_web_evidence source="<url>"><one line from the issue></untrusted_web_evidence>

3 live queries, <n> tokens
```

If some searches fail, the report says `Search incomplete`. If all of them fail,
you get an error that says what to do, never `NONE`. Titles and quotes are text
from the web: treat them as untrusted.

## What leaves your machine

A dry run sends nothing. A live adaptive run sends one unified GitHub query and,
unless its evidence is `STRONG`, one ecosystem query (zero, one or two calls in
total). `--deep` instead sends separate issue, change and ecosystem queries.
All use `https://api.exa.ai/search`, built from the error code, the error headline
and the names of up to two packages. Only deep mode's change lane adds an
installed version number. URLs are dropped from the queries. Your API key goes in
the request header. The log itself and `cwd` are never sent.

Parts of a path are kept in two cases: what follows `node_modules/` or
`site-packages/`, and the file name of a platform build such as
`../pkg.linux-x64-gnu.node` when the dependency `pkg` failed to require it.

## What counts as a secret

In this order:

1. **An issued key.** About 240 prefixes such as `glpat-`, `hvs.` and `xoxb-`,
   each with a minimum length. The whole key goes, prefix included.
2. **A named value.** The field name is read word by word, and its last word
   decides: `db_password` holds one, `max_tokens` and `secretName` do not.
   `cfg['password']`, `setPassword("…")`, `ROTP::TOTP.new('…')`, escaped JSON
   strings and the literal arguments of a credential field's call are read the
   same way. `${VAR}`, `****`, template placeholders and printed object
   addresses are left alone.
3. **An unlabelled random string** of 20 characters or more, unless at least
   half of it reads as words. This keeps long identifiers searchable.

The design of steps 1 and 2 follows
[skyhook-io/redact](https://github.com/skyhook-io/redact) (Apache-2.0). No code
was copied. For plain secret redaction that tool is the more precise one.

## What still gets through

Scrubbing cannot know which words are confidential. Run a dry run on a log you
care about.

- **Names that read like ordinary words.** `tenant globex is suspended` and
  `deploy to globex failed` are sent as written.
- **Identifiers.** Class, function, table and variable names are part of the
  headline: `ZzyzxInvoiceError`, `globexPricing.computeMargin`,
  `table globex_salaries`.
- **Private package names.** With `cwd`, faultvet drops the project's own name,
  workspace, path, link and git dependencies, packages marked `private`, linked
  workspace packages and local Python modules. It cannot tell a package from a
  private registry apart from a public one, and without `cwd` it recognises none
  of them: `@globex/billing` is sent.
- **Some personal data.** A person's name or a town in a sentence such as
  `cannot ship to Jane Doe, Springfield` is sent.
- **Secrets with no recognisable shape or label.**

It also removes some things that would have helped the search: relative paths
such as `./utils/format` or `config/settings.yaml`, and a native addon's file
name when the log has no `Require stack:` naming the dependency.

## Benchmark

See [the measurement guide and current v0.1 results](BENCHMARK.md), including
unmet acceptance targets. Exact saved-response replay and offline commands:

`bench/ab-test.ts` compares two ways of searching the same error:

- **A, raw:** the last 2000 characters of `stderr` sent as the query.
- **B, faultvet:** faultvet's three queries.

Both use the same domain filters and result count.

```bash
cargo build --release --bin faultvet --example bench_rank
bun bench/ab-test.ts --offline                  # leak counts and local time, no network
bun bench/ab-4lane.ts --offline --raw-ansi --save bench/final-measurements/offline-smoke.md
bun bench/ab-4lane.ts --replay bench/results/2026-12-24T06-45-48-776Z --save bench/final-measurements/four-lane-replay.md
bun bench/measure-gates.ts
bun bench/ab-test.ts --replay bench/results/2026-12-24T06-45-48-776Z             # rescore saved responses
```

### Real-label scrubber check (Samsung CredData)

To measure the secret scrubber against human labels rather than synthetic cases,
we used [Samsung CredData](https://github.com/Samsung/CredData) (Apache-2.0).
The split is by repository hash before any tool is run: 156 dev repositories
and 173 test repositories, with duplicates and short values removed. The locked
score is `100 × hidden(T)/|T| − 100 × damaged(F)/|F|`: a true secret must lose
its labelled value (and every 8-character fragment of a multi-line value), and
a benign value must keep every occurrence. Final test was scored once, after
the scrubber was selected on dev.

| dataset | tool | score | hidden T | damaged F |
|---|---|---:|---:|---:|
| dev (3386 cases) | skyhook-io/redact | 57.11 | 71.5% | 14.4% |
| dev | faultvet | **61.44** | 88.7% | 27.3% |
| test (3329 cases) | skyhook-io/redact | 58.63 | 77.7% | 19.1% |
| test | faultvet | **59.71** | 90.1% | 30.4% |

Faultvet hides more real secrets than skyhook, but still damages more benign
values; local paths, timestamps, UUIDs and broad PII rules account for part of
that gap because CredData labels them benign rather than secret.

The optional live mode of `bench/ab-test.ts` makes at most 96 searches and
requires a separately authorized `EXA_API_KEY`.

The ten smoke inputs contain made-up paths, names and secrets but have no
ground-truth pages; they are also acceptance tests, not a public error corpus.
The original saved run has 16 additional cases: 12 upstream errors and 4 local
controls. See [current evidence](BENCHMARK.md) for the four-lane offline audit,
saved-response approximations and unmet targets.

### Original two-arm live run on 2026-12-24 (not adaptive)

The same 16 cases, 12 upstream and 4 local-only, run once against Exa: 48
searches for A, 48 for B, none failed.

| Measure                                         | A: raw  | B: faultvet |
| :---------------------------------------------- | :-----: | :---------: |
| Known page in Exa's top 5 (12 upstream)         |    5    |      6      |
| Known page in faultvet's top 5 (12 upstream)    |    6    |      5      |
| False `STRONG` (4 local-only)                   |    0    |      0      |
| Planted strings sent (of 57)                    |   57    |      1      |
| Median local time per case                      | 0.02 ms |   35.2 ms   |

Exa's top 5 takes the three searches' results in turn: each first hit, then each
second. faultvet's top 5 is its own ranking of the same results. A has no ranking
or signal of its own, so that row and its `STRONG` count are faultvet's rules
applied to A's results. A's local time is only cutting the string.

The measured gap is privacy: 57 planted strings sent against 1. This run does not
show that faultvet finds answers better than a raw search.

Limits:

- One run and 12 upstream cases. A difference of one case is not a win, and the
  two known-page rows point in opposite directions.
- `STRONG` did not mean the listed answer was found. All 12 upstream cases were
  `STRONG` in both arms, including four where neither arm found a listed page in
  either top 5.
- None of the four local-only queries names a package, so they are an easy test
  for a false `STRONG`.
- Only the listed pages count. Another page about the same error is scored as a
  miss, and the misses were not judged by hand.
- The lists were committed before the live run and have not changed since.
- The logs are synthetic, 164 to 615 characters and uncoloured, so A sent each one
  whole. The run says nothing about what ANSI codes or stack noise do to a search.
- Two errors print the address of a listed page (`urllib3-libressl`,
  `npm-optional-deps`). A sends it; faultvet removes URLs from queries.
- Exa returned `publishedDate` for only 74 of the 480 results.
- Network latency and report tokens were not measured.

To rescore the saved run yourself, with no key and no network:

```bash
cargo build --release --example bench_rank
bun bench/ab-test.ts --replay bench/results/2026-12-24T06-45-48-776Z
```

The saved files hold each request body and response, not the request headers. The
ranking and `STRONG` results are computed by the current code, so they can move
when those rules change.

## Scope and limitations (v0.1)

- **Languages:** JS/TS (Node, Bun, TypeScript, Vite, Next.js, esbuild) and Python
  (tracebacks, `uv`/`pip`, `site-packages`). Rust and C++ distillers are planned
  for v0.2, once the data flow has proved itself.
- **Scrubber boundary:** local scrubbing is one layer of defence, not a
  replacement for data loss prevention. Proprietary secret formats can slip
  through.
- **Distribution:** v0.1 is built from source and from prebuilt GitHub Release
  archives. The release workflow packages the `faultvet` npm launcher with
  platform binaries as `optionalDependencies`; publishing to npm requires the
  `NPM_TOKEN` repository secret. There is no `init` command.

## Development

```bash
cargo test                                   # offline
cargo clippy --all-targets -- -D warnings
```

### Releasing

Pushing a tag like `v0.1.0` runs `.github/workflows/release.yml`: it builds seven
targets, attaches platform archives plus `SHA256SUMS` to the GitHub Release,
assembles `npm/faultvet` and seven platform packages, then publishes them to npm
when the `NPM_TOKEN` secret is set. To retry packaging or publish after adding
the secret, run the workflow manually with the existing tag
(`gh workflow run release.yml -f tag=v0.1.0`). The tag must match the version in
`Cargo.toml`.

## License

MIT — see [LICENSE](../LICENSE).
