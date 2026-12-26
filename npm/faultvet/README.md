# faultvet

Local-first crash and build-error debugger for JS/TS and Python, in the terminal
or as one MCP tool. It strips ANSI escapes, scrubs local paths and common
secrets, distills a searchable error signature, and shows the exact upstream
queries before a live search.

This npm package installs the compiled `faultvet` binary for your platform as an
optional dependency. Node.js 18+ is only needed for the launcher; the binary
itself has no Node runtime dependency.

```sh
npx faultvet diagnose --dry-run < error.log
npx faultvet --help
```

Set `EXA_API_KEY` for live searches through `api.exa.ai`; dry runs and local-only
diagnoses need no key and make zero network calls.

- Source, manual and privacy boundary: <https://github.com/Ramasanjaya22/faultvet>
- Prebuilt standalone binaries: <https://github.com/Ramasanjaya22/faultvet/releases>
- License: MIT
