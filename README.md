<img alt="A Node.js crash log with the local path and the token cut out. faultvet looks up the error, not the log, and strips paths and secrets first." src="docs/assets/banner.svg" width="100%">

# faultvet

faultvet takes a crash or build error from JS/TS or Python, removes local paths
and common secrets on your machine, and finds the GitHub issues, releases and
docs that mention the same error. Use it in the terminal or give it to your
coding agent as one MCP tool.

[Website](https://faultvet.pages.dev) · [Install](#install) · [Set up an agent](#give-it-to-your-agent) · [What leaves your machine](#privacy-boundary) · [Full manual](docs/README-full.md)

## See what would be sent

This is the crash from the picture. `--dry-run` needs no API key and makes no
network calls:

```bash
faultvet diagnose --dry-run <<'LOG'
Error [ERR_MODULE_NOT_FOUND]: Cannot find package 'zod' imported from /home/jdoe/work/acme-shop/src/missing.mjs
Authorization: Bearer not-a-real-token-8f3kQ2
LOG
```

In a terminal it looks like this:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/cli-dark.png">
  <img alt="faultvet dry run in a terminal. A red block shows ERR_MODULE_NOT_FOUND in zod, with 1 local path and 1 secret removed. Below it are the two searches a live run would send, and 0 network calls." src="docs/assets/cli-light.png" width="100%">
</picture>

Agents and pipes get the same report as plain text:

```text
faultvet dry run: nothing was sent
removed  1 local path, 1 secret
error    ERR_MODULE_NOT_FOUND in zod (JS/TS)
         Cannot find package 'zod'

A live run sends exactly these to api.exa.ai:
1  issues     GitHub issue pull request release zod ERR_MODULE_NOT_FOUND Cannot find package 'zod'
              only on github.com
2  ecosystem  zod ERR_MODULE_NOT_FOUND Cannot find package 'zod'
              only on nextjs.org, vite.dev, bun.sh, nodejs.org, typescriptlang.org, stackoverflow.com

0 network calls
```

Without `--dry-run`, those queries go to [Exa](https://exa.ai) and you get back
linked pages with dates, status and short quotes. That needs `EXA_API_KEY`, and
Exa bills live requests.

## Install

Download a build for Linux, macOS or Windows from
[Releases](https://github.com/Ramasanjaya22/faultvet/releases) and check it
against `SHA256SUMS`. The [install guide](docs/AGENT-INSTALL.md#1-install-the-binary)
has a script that does both. The npm package is not published yet.

To build it yourself you need Rust 1.88+ and a C compiler:

```bash
git clone https://github.com/Ramasanjaya22/faultvet.git
cd faultvet
cargo build --release   # binary: target/release/faultvet
```

## Give it to your agent

faultvet works with these agents. Each name links to its setup steps:

<table>
  <tr>
    <td align="center" width="150">
      <a href="docs/AGENT-INSTALL.md#claude-code"><picture><source media="(prefers-color-scheme: dark)" srcset="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.13.0/dark/claudecode-color.png"><img alt="Claude Code logo" src="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.13.0/light/claudecode-color.png" width="40" height="40"></picture></a><br>
      <a href="docs/AGENT-INSTALL.md#claude-code">Claude Code</a>
    </td>
    <td align="center" width="150">
      <a href="docs/AGENT-INSTALL.md#codex"><picture><source media="(prefers-color-scheme: dark)" srcset="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.13.0/dark/codex.png"><img alt="Codex logo" src="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.13.0/light/codex.png" width="40" height="40"></picture></a><br>
      <a href="docs/AGENT-INSTALL.md#codex">Codex</a>
    </td>
    <td align="center" width="150">
      <a href="docs/AGENT-INSTALL.md#opencode"><picture><source media="(prefers-color-scheme: dark)" srcset="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.13.0/dark/opencode.png"><img alt="OpenCode logo" src="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.13.0/light/opencode.png" width="40" height="40"></picture></a><br>
      <a href="docs/AGENT-INSTALL.md#opencode">OpenCode</a>
    </td>
    <td align="center" width="150">
      <a href="#other-clients"><picture><source media="(prefers-color-scheme: dark)" srcset="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.13.0/dark/cursor.png"><img alt="Cursor logo" src="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.13.0/light/cursor.png" width="40" height="40"></picture></a><br>
      <a href="#other-clients">Cursor</a>
    </td>
  </tr>
</table>

Paste this into Claude Code, Codex or OpenCode:

> Install and configure faultvet by following
> https://github.com/Ramasanjaya22/faultvet/blob/main/docs/AGENT-INSTALL.md.
> Download a prebuilt release (or use npm/source if needed), register the
> faultvet MCP server for the agent you are running in, install the bundled
> skill, and verify with `faultvet doctor` and a dry run. Never print, log or
> commit `EXA_API_KEY`. Report the binary path, config files changed and
> verification output.

### Other clients

For Cursor and other MCP clients, print a config and paste it in:

```bash
faultvet print-config --client cursor   # or claude, opencode, generic
```

The server has one tool, `diagnose_error`. Agents rarely call it without a rule
telling them when, so install the bundled skill too: `faultvet print-skill`
prints it. `faultvet doctor` checks the key, the skill and the local pipeline
without using the network. Exact commands and file paths for each agent are in
the [install guide](docs/AGENT-INSTALL.md#3-configure-the-mcp-server).

## Keep the log on disk

Piping `stderr` into a model already sends it through the model. `faultvet run`
executes the command directly, forwards both streams, and keeps a bounded local
stderr tail (256 KB) when the child fails:

```bash
faultvet run -- python3 -c 'raise RuntimeError("demo")'
faultvet diagnose --stderr-file .faultvet-last.log --dry-run
```

The saved log gets mode `0600`, is never overwritten and is created only on a
nonzero exit. Stdout is the fallback when stderr is empty, the child's exit
status is preserved, and Ctrl-C/`SIGTERM` still save the log. Pass the printed
`stderr_file` to `diagnose_error` with your `cwd` so relative paths resolve.

## What happens to a log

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

## How well the scrubber works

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

<img alt="Claude Haiku 5.5 on 23 crashes. Full log: 19 rebuilt, fake secrets sent in 23. Scrubbed log: 20 rebuilt, sent in 1. Error lines only: 20 rebuilt, sent in 0." src="docs/assets/repro.svg" width="100%">

Claude Haiku 5.5. We planted fake secrets in every log and counted the logs that
sent one to the model. Shorter is better on the right.

<details>
<summary>All three models</summary>

| Model | What the model sees | Reproduced | Cases sending a planted private string |
|---|---|---:|---:|
| Claude Haiku 5.5 | Full raw log | 19/23 | 23/23 |
| Claude Haiku 5.5 | faultvet scrub | 20/23 | 1/23 |
| Claude Haiku 5.5 | **Error and library lines only** | **20/23** | **0/23** |
| GLM 5.3 Flash | **Error and library lines only** | **20/23** | **0/23** |
| SWE-2 Flash | **Error and library lines only** | **19/23** | **0/23** |

</details>

The shortest input leaked nothing we planted and did about as well as the raw log.
The 23 cases cover openai, bcrypt, numpy, webpack, express and others; 11 need
specific data, files or a running server to fail.

This is a small test: one run per cell, so a gap of one or two cases means
nothing, and models may already know the famous errors. One GLM failure was a
timeout. `faultvet repro` is an early version of this:
[how to run it](docs/README-full.md#faultvet-repro-experimental).
[Every case, script and known limit](bench/repro/BENCHMARK.md).

## More

- [Full manual](docs/README-full.md): architecture, MCP tool contract, limits
- [Install guide for agents](docs/AGENT-INSTALL.md)
- [Benchmarks](docs/BENCHMARK.md), including the targets v0.1 does not meet
- [Bundled agent skill](skills/faultvet/SKILL.md)

`cargo test` runs offline. `cargo clippy --all-targets -- -D warnings` is the lint
gate. [MIT](LICENSE) licensed.
