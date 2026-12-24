# Real log capture README

All files in this directory were captured with `FORCE_COLOR=1 CLICOLOR_FORCE=1`
so ANSI colour codes are preserved. Each file is stderr from one command.

## Node v26.15.1

### `node_err_module_not_found.txt`
```sh
npm init -y
cat > package.json <<'EOF'
{"name":"real-logs","version":"1.0.0","type":"module"}
EOF
cat > import-missing.mjs <<'EOF'
import { nonexistent } from 'left-pad-esm-not-real';
EOF
FORCE_COLOR=1 CLICOLOR_FORCE=1 node import-missing.mjs 2>&1
```

### `node_err_require_esm.txt`
Node 26 replaced ERR_REQUIRE_ESM with ERR_REQUIRE_ASYNC_MODULE for `require()`
of ESM that has top-level await. This is the closest equivalent available here:
```sh
# node_modules/left-hand-pad-tla is a local ESM-only package with top-level await
cat > node_modules/left-hand-pad-tla/package.json <<'EOF'
{"name":"left-hand-pad-tla","version":"1.0.0","type":"module","main":"index.js"}
EOF
cat > node_modules/left-hand-pad-tla/index.js <<'EOF'
await Promise.resolve();
export const pad = (s) => s;
EOF
cat > require-tla.cjs <<'EOF'
const pkg = require('left-hand-pad-tla');
EOF
FORCE_COLOR=1 CLICOLOR_FORCE=1 node require-tla.cjs 2>&1
```

### `node_real_package_frame.txt`
Frame from inside a real installed npm package (data-uri-to-buffer v4.0.1):
```sh
npm install --no-save data-uri-to-buffer node-fetch
cat > real-pkg3.mjs <<'EOF'
import { dataUriToBuffer } from './node_modules/data-uri-to-buffer/dist/index.js';
dataUriToBuffer(undefined);  // triggers TypeError inside the package
EOF
FORCE_COLOR=1 CLICOLOR_FORCE=1 node real-pkg3.mjs 2>&1
```

### `node_syntax_error.txt`
```sh
cat > node-syntax.cjs <<'EOF'
function fib(n {
  return n;
}
EOF
FORCE_COLOR=1 CLICOLOR_FORCE=1 node node-syntax.cjs 2>&1
```

## Bun v1.4.5

### `bun_missing_package.txt`
```sh
cat > bun-missing.ts <<'EOF'
import { nonexistent } from 'does-not-exist-pkg-12345';
EOF
FORCE_COLOR=1 CLICOLOR_FORCE=1 bun run bun-missing.ts 2>&1
```

## Python 3.14

### `python_module_not_found.txt`
```sh
python3 -c "import nonexistent_module_xyz_99" 2>&1
```

### `python_chained_exception.txt`
```sh
cat > chain.py <<'EOF'
try:
    import nonexistent_chained_module_xyz
except ImportError as original:
    raise RuntimeError("Failed to initialise plugin 'qb-adapter'") from original
EOF
python3 chain.py 2>&1
```

### `python_attribute_error.txt`
```sh
python3 -c "x = {'name': 'test'}; x.append('oops')" 2>&1
```

### `python_syntax_error.txt`
```sh
cat > syntax-err.py <<'EOF'
def fib(n
    pass
EOF
python3 syntax-err.py 2>&1
```

## uv 0.11.23

### `uv_resolution_conflict.txt`
```sh
FORCE_COLOR=1 CLICOLOR_FORCE=1 uv pip compile \
  --no-deps --python python3 \
  <(printf "click==8.1.0\nclick==8.2.0\n") 2>&1
```

## pip 26.1.1

### `pip_conflict.txt`
```sh
FORCE_COLOR=1 CLICOLOR_FORCE=1 pip install --break-system-packages --dry-run --no-deps \
  -r <(printf "click==8.1.0\nclick==8.2.0\n") 2>&1
```

## pnpm 11.1.2

### `pnpm_unmet_peer.txt`
```sh
# react-dom@18 has peer react@^18; pin react@16 to trigger the conflict
cat > package.json <<'EOF'
{"name":"pnpm-peer","version":"1.0.0",
 "dependencies":{"react-dom":"^18.2.0","react":"^16.0.0"}}
EOF
FORCE_COLOR=1 CLICOLOR_FORCE=1 pnpm install --strict-peer-dependencies 2>&1
```
