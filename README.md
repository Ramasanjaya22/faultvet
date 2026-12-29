<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.svg">
  <img alt="faultvet: your stack trace is evidence. It scrubs local paths and tokens on your machine, distills the error signature, and shows the exact GitHub and ecosystem queries before a live search." src="docs/assets/banner-light.svg">
</picture>

# faultvet

**Before your stack trace goes into a search box, see exactly what survives scrubbing.**

faultvet is a local-first crash and build-error debugger for JS/TS and Python, in
the terminal or as one MCP tool. It strips ANSI escapes, scrubs local paths and
common secrets, distills the failure into a searchable signature, then looks up
upstream issues, releases and ecosystem changes through Exa. The dry run shows
every outbound query before anything is sent — no API key, no network calls.

`Rust 1.88+` · `MIT` · `JS/TS + Python` · `CLI + stdio MCP`

## Look before it leaves

Prebuilt archives for Linux (x64/arm64, glibc and musl), macOS (x64/arm64) and
Windows x64 live on the [Releases page](https://github.com/Ramasanjaya22/faultvet/releases),
with `SHA256SUMS`. The same release workflow builds the `faultvet` npm launcher
and its platform packages (`npm/faultvet`); npm publishing runs when the
repository's `NPM_TOKEN` secret is configured.

Or build from source (Rust 1.88 or newer, plus a C compiler for `rustls`/`ring`):

```bash
git clone https://github.com/Ramasanjaya22/faultvet.git
cd faultvet
cargo build --release
```

Now feed it a real Node failure and watch the local pass:

```bash
./target/release/faultvet diagnose --dry-run < tests/fixtures/node_missing.txt
```

```markdown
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

The fixture points at `/home/jdoe/work/acme-shop/src/missing.mjs`; its local path
was removed before the signature or queries existed.

## Install with an AI agent

Paste this prompt into Claude Code, Codex or OpenCode:

> Install and configure faultvet by following
> https://github.com/Ramasanjaya22/faultvet/blob/main/docs/AGENT-INSTALL.md.
> Download a prebuilt release (or use npm/source if needed), register the
> faultvet MCP server for the agent you are running in, install the bundled
> skill, and verify with `faultvet doctor` and a dry run. Never print, log or
> commit `EXA_API_KEY`. Report the binary path, config files changed and
> verification output.

The [agent install guide](docs/AGENT-INSTALL.md) has the full per-platform
download block, exact config paths and verification steps. Once `faultvet` is
installed (`~/.local/bin/faultvet` in these examples), the MCP registration
commands are:

**Claude Code** — writes `.mcp.json` in the current project (`--scope user` for
all projects):

```bash
claude mcp add faultvet --scope project \
  -e 'EXA_API_KEY=${EXA_API_KEY:-}' -- "$HOME/.local/bin/faultvet" mcp
```

**Codex** — writes `~/.codex/config.toml`; make sure its
`[mcp_servers.faultvet]` table includes `env_vars = ["EXA_API_KEY"]` so live
searches read the key from your environment:

```bash
codex mcp add faultvet -- "$HOME/.local/bin/faultvet" mcp
```

**OpenCode** — writes the global config (`~/.config/opencode/opencode.json`):

```bash
if [ -n "${EXA_API_KEY:-}" ]; then
  opencode mcp add faultvet --global --env 'EXA_API_KEY={env:EXA_API_KEY}' -- "$HOME/.local/bin/faultvet" mcp
else
  opencode mcp add faultvet --global -- "$HOME/.local/bin/faultvet" mcp
fi
```

Install the trigger skill for all three; Claude Code reads `.claude/skills`,
Codex and OpenCode read `.agents/skills`:

```bash
mkdir -p .claude/skills/faultvet .agents/skills/faultvet
"$HOME/.local/bin/faultvet" print-skill > .claude/skills/faultvet/SKILL.md
cp .claude/skills/faultvet/SKILL.md .agents/skills/faultvet/SKILL.md
```

Then reload the agent and call `diagnose_error` with `dry_run: true`. Check the
binary and skill with `faultvet doctor`.

## How a failure moves through it

1. **Scrub.** ANSI escapes and terminal noise go first. Local paths, IP addresses,
   issued keys, credential-named fields and unlabelled random strings are removed
   from the log on your machine.
2. **Distill.** The scrubber leaves the language, error code, package names and
   headline. With `--cwd`, package versions are read from the local project; the
   project is not uploaded.
3. **Search — only when asked.** Adaptive mode plans one GitHub issues/PRs/
   releases query, then an optional ecosystem query only if the first evidence
   is not `STRONG`. `--deep` runs issue, change and ecosystem lanes separately
   (up to three Exa calls). A local-only diagnosis makes zero calls.
4. **Return evidence, not a verdict.** Live reports rank linked upstream evidence
   with dates, status and short quotes. There is no cache, no agent loop and no
   automatic edit to your code. If some searches fail, the report says
   `Search incomplete` instead of guessing.

## Use it from an agent

`faultvet mcp` serves one stdio MCP tool, `diagnose_error`, designed to keep the
schema small in an agent's context. Print a ready config for your client:

```bash
./target/release/faultvet print-config --client cursor   # or claude, opencode, generic
```

The generic form looks like this:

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

`diagnose_error` takes exactly one of `stderr` or `stderr_file` (prefer the file
for long or sensitive logs), plus optional `cwd`, `lang_hint`, `max_tokens`,
`deep` and `dry_run`. A live upstream search needs `EXA_API_KEY`; local-only
diagnoses work without it. Exa bills live requests.

Agents rarely call a diagnostic tool on their own without a trigger rule. Export
the bundled skill so the tool gets used:

```bash
mkdir -p .agents/skills/faultvet .claude/skills/faultvet
./target/release/faultvet print-skill > .agents/skills/faultvet/SKILL.md
cp .agents/skills/faultvet/SKILL.md .claude/skills/faultvet/SKILL.md
```

Claude Code reads `.claude/skills`, while Codex and OpenCode read `.agents/skills`.
`faultvet doctor` reports
whether the key is set (never its value), local pipeline timing and whether the
skill is installed; it reads only and makes no network calls.

## Keep the log on disk

Piping `stderr` into a model already sends it through the model. `faultvet run`
executes the command directly, forwards both streams, and keeps a bounded local
stderr tail (256 KB) when the child fails:

```bash
./target/release/faultvet run -- python3 -c 'raise RuntimeError("demo")'
./target/release/faultvet diagnose --stderr-file .faultvet-last.log --dry-run
```

The saved log gets mode `0600`, is never overwritten and is created only on a
nonzero exit. Stdout is the fallback when stderr is empty, the child's exit
status is preserved, and Ctrl-C/`SIGTERM` still save the log. Pass the printed
`stderr_file` to `diagnose_error` with your `cwd` so relative paths resolve.

## Measured on real labels

The scrubber was tuned on human-labelled Samsung CredData, split by repository.
Dev was used to choose rules; the held-out test was scored once after the rules
were frozen. Score = `100 × hidden(T) / |T| − 100 × damaged(F) / |F|`
(higher is better):

| Dataset | Tool | Score | Hidden T | Damaged F |
|---|---|---:|---:|---:|
| Dev | skyhook-io/redact | 57.11 | 71.5% | 14.4% |
| Dev | **faultvet** | **61.44** | **88.7%** | 27.3% |
| Test (held out) | skyhook-io/redact | 58.63 | 77.7% | 19.1% |
| Test (held out) | **faultvet** | **59.71** | **90.1%** | 30.4% |

faultvet hides more labelled secrets than skyhook, and pays for it by damaging
more benign values (30.4% vs 19.1% on test). The rule set follows skyhook's
design (Apache-2.0, no code copied); the full rules and caveats are in the
manual.

## Experiment: a bug report you can share

Can a model rebuild a crash from the log alone, without seeing private code? We
gave it an error log and asked for a small script that raises the same error. A
script passes only if it fails the same way in the broken version **and** runs
cleanly in a healthy one.

| Model | What the model sees | Reproduced | Cases sending a planted private string |
|---|---|---:|---:|
| Claude Haiku 5.5 | Full raw log | 19/23 | 23/23 |
| Claude Haiku 5.5 | faultvet scrub | 20/23 | 1/23 |
| Claude Haiku 5.5 | **Error and library lines only** | **20/23** | **0/23** |
| GLM 5.3 Flash | **Error and library lines only** | **20/23** | **0/23** |
| SWE-2 Flash | **Error and library lines only** | **19/23** | **0/23** |

The shortest input leaked nothing we planted and did about as well as the raw log.
The 23 cases cover openai, bcrypt, numpy, webpack, express and others; 11 need
specific data, files or a running server to fail.

This is a small test: one run per cell, so a gap of one or two cases means
nothing, and models may already know the famous errors. One GLM failure was a
timeout. It is **not a faultvet command yet**.
[Every case, script and known limit](bench/repro/BENCHMARK.md).

## Privacy boundary

**What leaves:** a live request sends only the error code, headline, up to two
package names and — in deep mode's change lane — an installed version number to
`https://api.exa.ai/search`. The log itself and `cwd` are never sent. URLs are
dropped from queries. Run `--dry-run` to read the exact outbound text.

**What gets scrubbed:** about 240 issued-key prefixes, credential-named values
read word by word (including config indexing, setter calls and escaped strings),
and unlabelled random strings of 20+ characters unless at least half reads as
words. The part of a path after `node_modules/` or `site-packages/`, and a
platform build file name tied to a failed dependency, are kept because searches
need them.

**What still gets through:** scrubbing is pattern matching, not a guarantee. Names
that read like ordinary words, identifiers, private package names without `cwd`,
some personal data and secrets with no recognisable shape or label can survive.
Read the dry run before sending a log you care about. See
[What still gets through](docs/README-full.md#what-still-gets-through).

## Manual and checks

- [Install guide for AI agents](docs/AGENT-INSTALL.md) — step-by-step setup for
  Claude Code, Codex and OpenCode, including copy-paste commands, MCP config,
  skill paths and verification.
- [Full manual](docs/README-full.md) — architecture, MCP tool contract, privacy
  boundary, limitations and benchmark details.
- [Bundled agent skill](skills/faultvet/SKILL.md) — the trigger rules `print-skill`
  exports.
- [Benchmarks and measurement](docs/BENCHMARK.md) — how results are checked and
  which targets remain unmet.
- [License](LICENSE) — MIT.

For development, `cargo test` runs offline; `cargo clippy --all-targets -- -D warnings`
is the lint gate. v0.1 is built from source and supports JS/TS and Python.
