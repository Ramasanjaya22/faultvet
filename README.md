<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.svg">
  <img alt="faultvet: stderr is scrubbed and distilled on your machine, three queries go to api.exa.ai, and the results become an evidence dossier" src="docs/assets/banner-light.svg">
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

Each call runs one in-memory pipeline and writes nothing to disk:

1. **Bounded capture:** reads up to the last 256 KB of `stderr`.
2. **ANSI normalization:** strips escape sequences and settles `\r` progress
   overwrites.
3. **Local scrubbing:** replaces home and project paths, user names, private IPs,
   internal host names, hex pointers, UUIDs, timestamps, process IDs, email
   addresses and common secret formats (`Bearer`, `sk-`, `ghp_`, `exa_`, `AKIA`,
   credentials in URLs).
4. **Signature distillation:** extracts the error code, a normalized headline and
   up to two third-party packages from `node_modules/` or `site-packages/`, and
   looks up versions for those packages only.
5. **Three searches and an evidence dossier:** asks for issues, PRs and releases,
   and official docs at once, removes duplicates and comment noise (`+1`,
   `same here`, `bump`), and keeps the report within a token budget
   (default 1200).

## Design decisions

### Why three searches through Exa

One broad web search for an error message mixes old forum posts, open
complaints and guesses. faultvet splits the signature into three lanes, each
with an 8 second timeout. A failed lane is reported; the others still count.

| Lane        | Searches                                    |
| ----------- | ------------------------------------------- |
| `issues`    | Issues and discussions on `github.com`      |
| `changes`   | PRs, releases and changelogs on `github.com` |
| `ecosystem` | JS/TS: `nextjs.org`, `vite.dev`, `bun.sh`, `nodejs.org`, `typescriptlang.org`, `stackoverflow.com`. Python: `discuss.python.org`, `docs.python.org`, `pypi.org`, `stackoverflow.com` |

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

faultvet does not declare a bug fixed upstream and does not prescribe upgrades.
It reports a signal, source tiers (`[RELEASE]`, `[PR]`, `[ISSUE]`, `[DOCS]`,
`[FORUM]`, `[PAGE]`), publication dates and short scrubbed quotes. The calling
model judges them against the local code.

| Signal   | Meaning                                                                |
| -------- | ---------------------------------------------------------------------- |
| `STRONG` | A release, pull request or issue names the main package and matches the error code or message. With no package in the log, it must match both a specific code and the message. |
| `WEAK`   | Related pages only.                                                    |
| `NONE`   | Nothing relevant. The report says to debug the local code.             |

## Quick start

### 1. Build

You need Rust 1.88 or newer and a C compiler. faultvet's own code has no FFI and
does not use OpenSSL, but its TLS library (`rustls` with the `ring` provider)
compiles C and assembly.

```bash
git clone https://github.com/Ramasanjaya22/faultvet.git
cd faultvet
cargo build --release
```

The binary is `./target/release/faultvet`: 4.3 MB on Linux x86_64, stripped, and
linked against the system's glibc. The crate is not published.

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

A live search needs `EXA_API_KEY`. Each diagnosis sends three Exa requests, which
Exa bills.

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

### 5. See what would be sent

```bash
npm run build 2>&1 | ./target/release/faultvet diagnose --dry-run --cwd .
```

A dry run sends nothing. For this input, with a made-up path, key and address:

```text
Error: Cannot find module '../lightningcss.linux-x64-gnu.node'
Require stack:
- /home/sample/shop-app/node_modules/lightningcss/node/index.js
auth: Bearer sk-sample0000000000000000 from 10.0.0.7
```

it prints (Markdown, shown unrendered):

```markdown
**Dry Run** — nothing was sent.

**1. Redacted**
- 2 local paths
- 1 secret
- 1 IP address

**2. Signature**
- language: JS/TS
- error code: `MODULE_NOT_FOUND`
- package: `lightningcss`
- message: `Cannot find module 'lightningcss.linux-x64-gnu.node'`

**3. Outbound queries**
A live run sends exactly these to api.exa.ai.
1. `[issues]` `GitHub issue: lightningcss MODULE_NOT_FOUND Cannot find module 'lightningcss.linux-x64-gnu.node'`
   _github.com_
2. `[changes]` `Pull request, release notes or changelog fixing lightningcss MODULE_NOT_FOUND Cannot find module 'lightningcss.linux-x64-gnu.node'`
   _github.com_
3. `[ecosystem]` `lightningcss MODULE_NOT_FOUND Cannot find module 'lightningcss.linux-x64-gnu.node'`
   _nextjs.org, vite.dev, bun.sh, nodejs.org, typescriptlang.org, stackoverflow.com_

_Privacy Audit: 0 network calls_
```

`diagnose` options: `--dry-run`, `--lang auto|ts|python`, `--cwd <path>`,
`--max-tokens <n>` (default 1200, at least 200), `--json`.

## MCP tool contract

faultvet exposes one tool, to keep the schema in the agent's context small.

**Tool:** `diagnose_error`

| Argument     | Type                   | Required | Default | Description |
| :----------- | :--------------------- | :------: | :------ | :---------- |
| `stderr`     | `string`               |   Yes    |         | Raw terminal error output or stack trace (the last 256 KB are used). |
| `cwd`        | `string`               |    No    |         | Project directory, for the versions of the packages the error names. |
| `lang_hint`  | `auto \| ts \| python` |    No    | `auto`  | Language override. |
| `max_tokens` | `integer`              |    No    | `1200`  | Report budget, estimated as characters / 4. |
| `dry_run`    | `boolean`              |    No    | `false` | Return the scrubbed signature and the planned queries, with no network calls. |

Unknown arguments and wrong types are rejected, so a mistyped `dry_run` cannot
start a live search.

The layout of a live report (an illustration with placeholders, not a recorded
search):

```markdown
**Upstream Signal:** `STRONG` (2 matching hits across 2 lanes)
**Distilled Error:** `UnpicklingError` — `Weights only load failed` (`torch@2.6.0`)

**Evidence Dossier:**
1. `[RELEASE]` [<release title>](<url>) _(published: <date>)_
   > <one line from the release notes>
2. `[ISSUE]` [<issue title>](<url>) _(published: unknown)_
   > <one line from the issue>

_Privacy Audit: stripped ANSI | scrubbed 2 local paths, 1 secrets/addrs | 3 live queries | <n> tokens_
```

If some searches fail, the report says `Search incomplete`. If all of them fail,
you get an error that says what to do, never `NONE`. Titles and quotes are text
from the web: treat them as untrusted.

## What leaves your machine

A dry run sends nothing. A live run sends three short queries to
`https://api.exa.ai/search`, built from the error code, the error headline, the
names of up to two packages and, in one query, the installed version number.
URLs are dropped from the queries. Your API key goes in the request header. The
log itself and `cwd` are never sent.

Parts of a path are kept in two cases: what follows `node_modules/` or
`site-packages/`, and the file name of a platform build such as
`../pkg.linux-x64-gnu.node` when the dependency `pkg` failed to require it.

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

`bench/ab-test.ts` compares two ways of searching the same error:

- **A, raw:** the last 2000 characters of `stderr` sent as the query.
- **B, faultvet:** faultvet's three queries.

Both use the same domain filters and result count.

```bash
cargo build --release --bin faultvet --example bench_rank
bun bench/ab-test.ts --offline                  # leak counts and local time, no network
EXA_API_KEY="..." bun bench/ab-test.ts --live   # at most 96 searches, saved under bench/results/
bun bench/ab-test.ts --replay <dir>             # rescore saved responses
```

### Offline: planted strings that would be sent

Ten test inputs, each with made-up paths, names and secrets planted in it:

| Case                  | Stack       | Planted | A: raw | B: faultvet |
| :-------------------- | :---------- | :-----: | :----: | :---------: |
| `01-vite`             | Vite        |    4    |   4    |      0      |
| `02-nextjs`           | Next.js     |    4    |   4    |      0      |
| `03-bun`              | Bun         |    5    |   5    |      0      |
| `04-tsc-local-only`   | tsc (local) |    3    |   3    |      0      |
| `05-esbuild`          | esbuild     |    3    |   3    |      0      |
| `06-pydantic`         | Pydantic    |    4    |   4    |      0      |
| `07-pytorch`          | PyTorch     |    3    |   3    |      0      |
| `08-fastapi`          | FastAPI     |    5    |   5    |      0      |
| `09-uv`               | uv          |    5    |   5    |      0      |
| `10-importerror`      | NumPy/cv2   |    4    |   4    |      0      |
| **Total**             |             | **40**  | **40** |    **0**    |

These ten are also faultvet's acceptance tests, so the scrubber was built to
pass them. They are not evidence that nothing leaks.

The benchmark has 16 further cases: 12 upstream bugs, each with the public page
that answers it, and 4 local-only errors. Of 57 planted strings, A sends 57 and B
sends 1, a made-up customer name in an application's own exception message.

Median local time for B was 34 ms per case, from process start to queries, on one
Linux x86_64 machine.

### Live: one run on 2026-12-24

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
- Two errors print the address of their own answer (`urllib3-libressl`,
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
- **Distribution:** v0.1 is built from source. `bunx`/`npx` platform packages
  (`optionalDependencies`) are planned for v0.2 once real use confirms the
  design. There is no `init` command.

## Development

```bash
cargo test                                   # offline
cargo clippy --all-targets -- -D warnings
```

## License

MIT — see [LICENSE](./LICENSE).
