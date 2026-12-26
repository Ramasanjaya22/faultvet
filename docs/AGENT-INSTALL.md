# faultvet install guide for AI agents

This page is written for Claude Code, Codex and OpenCode agents that have been
asked to **install, configure and verify faultvet** on the user's machine. Follow
the steps in order and stop at the first command that fails.

Rules for the agent:

- Do not print, log or commit `EXA_API_KEY`. Never put a real key in a project
  file; use the environment-variable placeholders shown below.
- Dry runs and local-only diagnoses need no API key and make zero network calls.
  A live search needs `EXA_API_KEY` in the MCP server's environment.
- Do not rewrite unrelated files. When editing a config file, preserve existing
  entries and leave only the minimal faultvet change.
- Use an absolute path for the binary in MCP configs; GUI clients may not have
  the same `PATH` as your shell.

## Let an agent do it

Paste this prompt into Claude Code, Codex or OpenCode:

> Install and configure faultvet by following
> `https://github.com/Ramasanjaya22/faultvet/blob/main/docs/AGENT-INSTALL.md`.
> Install the binary, configure the faultvet MCP server for the agent you are
> running in, install the bundled skill, then verify with `faultvet doctor` and
> a dry run. Do not print, log or commit `EXA_API_KEY`. Report the binary path,
> the config files changed and the verification output.

## 1. Install the binary

First check whether it is already available:

```sh
command -v faultvet && faultvet --version
```

### Fast path: prebuilt release archive (Linux, macOS, WSL)

This needs no Rust toolchain and no Node.js. It downloads the archive, verifies
`SHA256SUMS`, and installs the binary to `~/.local/bin/faultvet`.

```sh
set -eu
REPO="Ramasanjaya22/faultvet"
TAG="$(gh release view --repo "$REPO" --json tagName --jq .tagName 2>/dev/null \
  || curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" \
  | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
[ -n "$TAG" ] || { echo "Could not determine the latest faultvet release"; exit 1; }

case "$(uname -s):$(uname -m)" in
  Linux:x86_64|Linux:amd64)
    if ls /lib/ld-musl-* >/dev/null 2>&1 || ldd --version 2>&1 | grep -qi musl; then libc=musl; else libc=gnu; fi
    target="x86_64-unknown-linux-${libc}" ;;
  Linux:aarch64|Linux:arm64)
    if ls /lib/ld-musl-* >/dev/null 2>&1 || ldd --version 2>&1 | grep -qi musl; then libc=musl; else libc=gnu; fi
    target="aarch64-unknown-linux-${libc}" ;;
  Darwin:arm64) target="aarch64-apple-darwin" ;;
  Darwin:x86_64) target="x86_64-apple-darwin" ;;
  *) echo "No shell installer for $(uname -s) $(uname -m); use npm or the Windows .zip asset"; exit 1 ;;
esac

asset="faultvet-${TAG}-${target}.tar.gz"
tmp="$(mktemp -d)"
if ! command -v gh >/dev/null 2>&1 || ! gh release download "$TAG" --repo "$REPO" --dir "$tmp" \
  --pattern "$asset" --pattern SHA256SUMS; then
  curl -fsSL -o "$tmp/$asset" "https://github.com/$REPO/releases/download/$TAG/$asset"
  curl -fsSL -o "$tmp/SHA256SUMS" "https://github.com/$REPO/releases/download/$TAG/SHA256SUMS"
fi
if command -v sha256sum >/dev/null 2>&1; then
  (cd "$tmp" && sha256sum -c SHA256SUMS --ignore-missing)
else
  (cd "$tmp" && grep "  $asset\$" SHA256SUMS | shasum -a 256 -c -)
fi
mkdir -p "$HOME/.local/bin"
tar -xzf "$tmp/$asset" -C "$tmp"
install -m 0755 "$tmp/faultvet" "$HOME/.local/bin/faultvet"
rm -rf "$tmp"
export PATH="$HOME/.local/bin:$PATH"
faultvet --version
```

If `~/.local/bin` is not on the user's `PATH`, either tell the user to add it or
keep using the absolute path `$HOME/.local/bin/faultvet`. On Windows, download
`faultvet-v<version>-x86_64-pc-windows-msvc.zip` from
<https://github.com/Ramasanjaya22/faultvet/releases> with npm or `gh`, extract
`faultvet.exe`, and place it on `PATH`.

### npm (Node.js 18+, once the package is published)

```sh
if command -v npm >/dev/null 2>&1 && npm view faultvet version >/dev/null 2>&1; then
  npm install -g faultvet
fi
```

The npm launcher installs the right platform package as an optional dependency.
If a global npm bin directory is not on `PATH`, use the path printed by
`npm prefix -g` + `/bin/faultvet`.

### From source (Rust 1.88+)

Use this when no release asset fits or the user wants a local build:

```sh
cargo install --git https://github.com/Ramasanjaya22/faultvet.git --locked --root "$HOME/.local"
```

The binary is `$HOME/.local/bin/faultvet`.

## 2. Verify the binary locally

```sh
BIN="$(command -v faultvet || printf '%s' "$HOME/.local/bin/faultvet")"
"$BIN" --version
"$BIN" doctor
printf "Error: Cannot find package 'zod' imported from /home/demo/app/src/x.mjs\n" \
  | "$BIN" diagnose --dry-run
```

`doctor` is read-only, makes no network calls, and never prints the API key's
value. The dry run must print `**Dry Run** — nothing was sent.` and a redacted
local path.

## 3. Configure the MCP server

Use the agent that is running you. All three register one stdio server named
`faultvet` with command `<absolute path>/faultvet` and argument `mcp`.

### Claude Code

Project config (writes `.mcp.json` in the current directory):

```sh
claude mcp add faultvet --scope project \
  -e 'EXA_API_KEY=${EXA_API_KEY:-}' -- "$BIN" mcp
```

Use `--scope user` instead of `--scope project` to make it available in every
project. The `${EXA_API_KEY:-}` placeholder is expanded by Claude Code at launch,
so no secret is written to the file. Check it with `claude mcp get faultvet`.

Equivalent `.mcp.json` entry when merging into an existing file:

```json
{
  "mcpServers": {
    "faultvet": {
      "type": "stdio",
      "command": "/absolute/path/to/faultvet",
      "args": ["mcp"],
      "env": { "EXA_API_KEY": "${EXA_API_KEY:-}" }
    }
  }
}
```

### Codex

`codex mcp add` writes `~/.codex/config.toml`:

```sh
codex mcp add faultvet -- "$BIN" mcp
```

To let live searches read `EXA_API_KEY` from your shell environment without
copying the key into the config, make sure the server table contains
`env_vars = ["EXA_API_KEY"]`:

```toml
[mcp_servers.faultvet]
command = "/absolute/path/to/faultvet"
args = ["mcp"]
env_vars = ["EXA_API_KEY"]
```

Check with `codex mcp get faultvet`. Do not add an `env` table with a real key
unless the user asks for it; `env_vars` forwards the variable from the parent
environment.

### OpenCode

OpenCode v2 stores local MCP servers under `mcp.servers`. Add it globally so the
project file does not need to be edited:

```sh
if [ -n "${EXA_API_KEY:-}" ]; then
  opencode mcp add faultvet --global --env 'EXA_API_KEY={env:EXA_API_KEY}' -- "$BIN" mcp
else
  opencode mcp add faultvet --global -- "$BIN" mcp
fi
```

`{env:EXA_API_KEY}` is OpenCode's environment placeholder, not a secret; the
conditional omits it when the user has no key yet (dry runs and local-only
diagnoses still work). Without `--global`, OpenCode writes `opencode.json` in
the current project. Check with `opencode mcp list`.

Older OpenCode configs may use `mcp.faultvet` directly; the v2 form above is the
current schema. `faultvet print-config --client opencode` prints a compatible
snippet if you need to merge manually.

## 4. Install the bundled skill

The skill tells the agent when to call `diagnose_error`. Install it at project
level (inside the user's repository) or user level:

```sh
# Claude Code reads .claude/skills/faultvet/SKILL.md
mkdir -p .claude/skills/faultvet .agents/skills/faultvet
"$BIN" print-skill > .claude/skills/faultvet/SKILL.md

# Codex and OpenCode read .agents/skills/faultvet/SKILL.md
cp .claude/skills/faultvet/SKILL.md .agents/skills/faultvet/SKILL.md
```

For a per-user install instead of a project install:

```sh
mkdir -p "$HOME/.claude/skills/faultvet" "$HOME/.agents/skills/faultvet"
"$BIN" print-skill > "$HOME/.claude/skills/faultvet/SKILL.md"
cp "$HOME/.claude/skills/faultvet/SKILL.md" "$HOME/.agents/skills/faultvet/SKILL.md"
```

Path summary:

| Agent | MCP configuration | Skill locations |
| --- | --- | --- |
| Claude Code | `.mcp.json` or `claude mcp add` | `.claude/skills/faultvet/SKILL.md` or `~/.claude/skills/faultvet/SKILL.md` |
| Codex | `~/.codex/config.toml` or `codex mcp add` | `.agents/skills/faultvet/SKILL.md` or `~/.agents/skills/faultvet/SKILL.md` |
| OpenCode | `opencode.json` or `~/.config/opencode/opencode.json` | `.opencode/skills/faultvet/SKILL.md`, `.agents/skills/faultvet/SKILL.md`, or `~/.config/opencode/skills/faultvet/SKILL.md` |

OpenCode also loads `.agents/skills` and `.claude/skills` for compatibility, so
the two locations above cover all three agents.

## 5. Verify and report

1. Run `"$BIN" doctor` in the target project. It reports whether the key is set,
   local pipeline timing, and whether the skill is in `.agents`, `.claude` or
   `.cursor` under that directory.
2. Check the MCP registration:
   - Claude Code: `claude mcp get faultvet`
   - Codex: `codex mcp get faultvet`
   - OpenCode: `opencode mcp list`
3. Restart or reload the agent so it picks up the MCP config and skill.
4. Ask the agent to call `diagnose_error` with `dry_run: true` and a sample
   third-party error. Expect a `**Dry Run**` result and `_Privacy Audit: 0 network calls_`.
   Do not use a real customer log for this smoke test.
5. Report to the user: installed binary path and version, config file(s)
   changed, skill path(s), and whether `EXA_API_KEY` was detected (never its
   value). If `EXA_API_KEY` is absent, say live searches are skipped until the
   user exports it, while dry runs and local-only diagnoses work now.
