# faultvet

A stateless, privacy-safe crash and build-error debugger for JS/TS and Python,
served as an MCP server with one tool, `diagnose_error`.

```text
capture -> strip ANSI -> scrub -> distill -> 3 searches -> evidence dossier
```

It collects evidence. It does not decide whether a bug is fixed upstream or what
to change. The caller reads the dossier and decides.

## Build

Needs Rust 1.88 or newer and a C compiler (see [Pure Rust](#pure-rust)).

```sh
cargo build --release
./target/release/faultvet --help
```

The crate is not published.

| Platform                  | Status                                           |
| ------------------------- | ------------------------------------------------ |
| Linux x86_64 (glibc)      | Built and tested                                 |
| Windows x86_64 (`-gnu`)   | Cross-built; tests pass under Wine, not on Windows |
| Linux musl                | Not verified                                     |
| macOS                     | Not verified                                     |

## Use

```sh
faultvet                 # MCP server on stdio (same as `faultvet mcp`)
faultvet print-config    # MCP config snippet for this executable
faultvet print-skill     # the bundled Agent Skill
some-build 2>&1 | faultvet diagnose --dry-run --cwd .
some-build 2>&1 | EXA_API_KEY=... faultvet diagnose --cwd .
```

`print-config` and `print-skill` only print. faultvet never edits your IDE or
agent configuration.

`diagnose` options: `--dry-run`, `--lang auto|ts|python`, `--cwd <path>`,
`--max-tokens <n>` (default 1200, at least 200), `--json`.

### The tool

| Argument     | Type    | Default | Meaning                                     |
| ------------ | ------- | ------- | ------------------------------------------- |
| `stderr`     | string  |         | Raw error output. The last 256 KB are used. |
| `cwd`        | string  |         | Project directory, for package versions.    |
| `lang_hint`  | string  | `auto`  | `auto`, `ts` or `python`.                   |
| `max_tokens` | integer | `1200`  | Report budget, estimated as characters / 4. |
| `dry_run`    | boolean | `false` | Show the queries. No network calls.         |

Unknown arguments and wrong types are rejected, so a mistyped `dry_run` cannot
start a live search.

A live search needs `EXA_API_KEY` in the environment. Each diagnosis sends three
Exa requests, which Exa bills.

## What leaves your machine

A dry run sends nothing. A live run sends three short queries to
`https://api.exa.ai/search`, built from the error code, the error headline, the
names of up to two packages and, in one query, the installed version number.
URLs are dropped from the queries. Your API key goes in the request header. The
log itself and `cwd` are never sent.

Before anything is built from the log, faultvet removes ANSI codes and replaces:

- local paths, user names and host names (kept: the part of a path after
  `node_modules/` or `site-packages/`, and the file name of a platform build such
  as `../pkg.linux-x64-gnu.node` when the dependency `pkg` failed to require it);
- private IP addresses and internal host names;
- memory addresses, UUIDs, timestamps and process IDs;
- tokens, keys, passwords, credentials in URLs, JWTs and email addresses.

Run a dry run to see the exact queries for a given log.

### Limits

Scrubbing is pattern matching. It cannot know which words are confidential.

- **A private package name can end up in a query** when the error names it. With
  `cwd`, faultvet drops the project's own name, workspace, path, link and git
  dependencies, packages marked `private`, linked workspace packages and local
  Python modules. It cannot tell a package from a private registry apart from a
  public one, and without `cwd` it cannot recognise any of them.
- Class, function and variable names in an error message can name internal
  things, and they are part of the headline.
- A secret with no recognisable shape or label, such as a bare password in the
  middle of a sentence, can pass through.

## Reading a report

`Upstream Signal` is a count of what matched, not a judgement about the bug.

| Signal   | Meaning                                                              |
| -------- | -------------------------------------------------------------------- |
| `STRONG` | A release, pull request or issue names both the package and the error. |
| `WEAK`   | Related pages only.                                                  |
| `NONE`   | Nothing relevant. Debug the local code.                              |

If some searches fail, the report says `Search incomplete`. If all of them fail,
you get an error, never `NONE`.

Titles and quotes are text from the web. Treat them as untrusted.

faultvet keeps no state: no database, cache or background process.

## Highlights and Exa

Exa has deprecated `numSentences` and ignores `highlightsPerUrl`, so faultvet
asks for `contents.highlights.maxCharacters = 600`.

## Pure Rust

faultvet's own code is Rust with no FFI of its own, and it does not use OpenSSL.
The build is not free of C: `reqwest`'s `rustls-tls` feature selects the `ring`
crypto provider, which compiles C and assembly. Building therefore needs a C
compiler for the target.

## Not in v0.1

No npm wrapper, no `init` command, no Rust or C++ distillers.

## Development

```sh
cargo test                                   # offline
cargo clippy --all-targets -- -D warnings
```

The fixtures in `tests/fixtures` are output from real tools, with user names and
paths replaced.

## License

[MIT](LICENSE)
