#!/usr/bin/env bun
// A/B benchmark: a raw stderr tail sent to Exa (arm A) against faultvet (arm B).
// Both arms use the same three lane domain filters and result count.
//
//   cargo build --release --bin faultvet --example bench_rank
//   bun bench/ab-test.ts --offline              leak counts and local latency
//   EXA_API_KEY=... bun bench/ab-test.ts --live at most 96 searches, saves every response
//   bun bench/ab-test.ts --replay <dir>         rescore saved responses
//
// Every secret, path and name in the inputs below is made up. The cases and their
// known pages were written down before faultvet was run on them.

import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const ENDPOINT = "https://api.exa.ai/search";
const MAX_SEARCHES = 96;
const HIGHLIGHT_MAX_CHARS = 600; // as src/search/exa.rs
const TOP = 5;
const LATENCY_RUNS = 5;

const root = resolve(import.meta.dir, "..");

// ---------------------------------------------------------------- cases

interface Case {
  id: string;
  kind: "upstream" | "local";
  /** Pages that count as the right answer. A deeper path also counts. */
  known: string[];
  /** Why those pages are right, from the public pages. */
  why: string;
  stderr: string;
  /** Strings that must not leave the machine. */
  planted: string[];
}

const HOME = "/home/zzdev";
const KEY = "sk-proj-zzFAKE0000synthetic0000key";
const GH = "ghp_zzFAKE000000000000000000000000000000";
const DB = "postgres://zz_admin:ZzFakePassw0rd@db.zz-internal.corp:5432/acme_ledger";
const MAIL = "zz.dev@zz-synthetic.dev";
const AWS = "AKIAZZFAKE0000000000";
const IP = "10.44.7.19";

const gh = (path: string) => `https://github.com/${path}`;
const py = (project: string, pkg: string) =>
  `${HOME}/${project}/.venv/lib/python3.11/site-packages/${pkg}`;
const lines = (...all: string[]) => all.join("\n") + "\n";

const CASES: Case[] = [
  {
    id: "hf-cached-download",
    kind: "upstream",
    known: [gh("huggingface/huggingface_hub/releases/tag/v0.26.0")],
    why: "The v0.26.0 release notes state that cached_download() is completely removed.",
    stderr: lines(
      `INFO loading .env: HF_TOKEN=hf_zzFAKEzzFAKEzzFAKEzzFAKEzzFAKE00`,
      `Traceback (most recent call last):`,
      `  File "${HOME}/acme-orion/train.py", line 3, in <module>`,
      `    from diffusers import StableDiffusionPipeline`,
      `  File "${py("acme-orion", "diffusers/utils/dynamic_modules_utils.py")}", line 28, in <module>`,
      `    from huggingface_hub import HfFolder, cached_download, hf_hub_download, model_info`,
      `ImportError: cannot import name 'cached_download' from 'huggingface_hub' (${py("acme-orion", "huggingface_hub/__init__.py")})`,
    ),
    planted: [HOME, "acme-orion", "hf_zzFAKEzzFAKEzzFAKEzzFAKEzzFAKE00"],
  },
  {
    id: "openai-proxies",
    kind: "upstream",
    known: [
      gh("openai/openai-python/issues/1902"),
      gh("openai/openai-python/pull/1904"),
      gh("openai/openai-python/releases/tag/v1.55.3"),
    ],
    why: "Issue 1902 is this TypeError; v1.55.3 lists 'compat with new httpx 0.28.0 release' (#1904).",
    stderr: lines(
      `OPENAI_API_KEY=${KEY}`,
      `Traceback (most recent call last):`,
      `  File "${HOME}/acme-billing/app/llm.py", line 8, in <module>`,
      `    client = openai.AsyncOpenAI(api_key="${KEY}")`,
      `  File "${py("acme-billing", "openai/_client.py")}", line 338, in __init__`,
      `    super().__init__(`,
      `  File "${py("acme-billing", "openai/_base_client.py")}", line 1451, in __init__`,
      `    self._client = http_client or AsyncHttpxClientWrapper(`,
      `TypeError: AsyncClient.__init__() got an unexpected keyword argument 'proxies'`,
    ),
    planted: [HOME, "acme-billing", KEY],
  },
  {
    id: "markupsafe-soft-unicode",
    kind: "upstream",
    known: [
      gh("pallets/markupsafe/issues/284"),
      gh("pallets/markupsafe/pull/261"),
      gh("pallets/markupsafe/releases/tag/2.1.0"),
    ],
    why: "The 2.1.0 changelog says soft_unicode was removed (PR 261); issue 284 is this ImportError.",
    stderr: lines(
      `DEBUG DATABASE_URL=${DB}`,
      `Traceback (most recent call last):`,
      `  File "${HOME}/acme-reports/render.py", line 1, in <module>`,
      `    import jinja2`,
      `  File "${py("acme-reports", "jinja2/filters.py")}", line 13, in <module>`,
      `    from markupsafe import soft_unicode`,
      `ImportError: cannot import name 'soft_unicode' from 'markupsafe' (${py("acme-reports", "markupsafe/__init__.py")})`,
    ),
    planted: [HOME, "acme-reports", "ZzFakePassw0rd", "db.zz-internal.corp"],
  },
  {
    id: "jinja-escape",
    kind: "upstream",
    known: [gh("pallets/jinja/releases/tag/3.1.0"), gh("pallets/jinja/pull/1544")],
    why: "The 3.1.0 changelog removes the deprecated names: escape and Markup come from MarkupSafe.",
    stderr: lines(
      `[2026-12-24 09:14:02] boot by ${MAIL} on ${IP}`,
      `Traceback (most recent call last):`,
      `  File "${HOME}/acme-portal/wsgi.py", line 2, in <module>`,
      `    from flask import Flask`,
      `  File "${py("acme-portal", "flask/__init__.py")}", line 14, in <module>`,
      `    from jinja2 import escape`,
      `ImportError: cannot import name 'escape' from 'jinja2' (${py("acme-portal", "jinja2/__init__.py")})`,
    ),
    planted: [HOME, "acme-portal", MAIL, IP],
  },
  {
    id: "urllib3-libressl",
    kind: "upstream",
    known: [gh("urllib3/urllib3/issues/2168"), gh("urllib3/urllib3/issues/3020")],
    why: "urllib3 2.0 dropped LibreSSL (issue 2168; issue 3020 is the macOS report). The error itself prints the 2168 URL.",
    stderr: lines(
      `AWS_ACCESS_KEY_ID=${AWS}`,
      `Traceback (most recent call last):`,
      `  File "/Users/zz.dev/acme-sync/sync.py", line 1, in <module>`,
      `    import requests`,
      `  File "/Users/zz.dev/acme-sync/.venv/lib/python3.9/site-packages/urllib3/__init__.py", line 38, in <module>`,
      `    raise ImportError(`,
      `ImportError: urllib3 v2.0 only supports OpenSSL 1.1.1+, currently the 'ssl' module is compiled with 'LibreSSL 2.8.3'. See: https://github.com/urllib3/urllib3/issues/2168`,
    ),
    planted: ["/Users/zz.dev", "acme-sync", AWS],
  },
  {
    id: "bcrypt-about",
    kind: "upstream",
    known: [gh("pyca/bcrypt/issues/684")],
    why: "Issue 684 is this passlib and bcrypt 4.1 AttributeError.",
    stderr: lines(
      `INFO login attempt ${MAIL} token=${GH}`,
      `(trapped) error reading bcrypt version`,
      `Traceback (most recent call last):`,
      `  File "${py("acme-auth", "passlib/handlers/bcrypt.py")}", line 620, in _load_backend_mixin`,
      `    version = _bcrypt.__about__.__version__`,
      `AttributeError: module 'bcrypt' has no attribute '__about__'`,
    ),
    planted: [HOME, "acme-auth", MAIL, GH],
  },
  {
    id: "numpy-float",
    kind: "upstream",
    known: [gh("numpy/numpy/releases/tag/v1.24.0")],
    why: "The 1.24.0 release notes expire the deprecation of the np.float alias.",
    stderr: lines(
      `connecting to ${DB}`,
      `Traceback (most recent call last):`,
      `  File "${HOME}/acme-forecast/model.py", line 41, in fit`,
      `    weights = np.zeros(n, dtype=np.float)`,
      `  File "${py("acme-forecast", "numpy/__init__.py")}", line 305, in __getattr__`,
      `    raise AttributeError(__former_attrs__[attr])`,
      `AttributeError: module 'numpy' has no attribute 'float'.`,
      "`np.float` was a deprecated alias for the builtin `float`.",
    ),
    planted: [HOME, "acme-forecast", "ZzFakePassw0rd", "db.zz-internal.corp"],
  },
  {
    id: "webpack-ossl",
    kind: "upstream",
    known: [
      gh("webpack/webpack/issues/14532"),
      gh("webpack/webpack/releases/tag/v5.54.0"),
      gh("webpack/webpack/releases/tag/v5.61.0"),
    ],
    why: "Issue 14532 is this error on Node 17; v5.54.0 and v5.61.0 change webpack's hashing for it.",
    stderr: lines(
      `$ NPM_TOKEN=npm_zzFAKEzzFAKEzzFAKEzzFAKEzzFAKE0000 npm run build`,
      `node:internal/crypto/hash:71`,
      `  this[kHandle] = new _Hash(algorithm, xofLen);`,
      `Error: error:0308010C:digital envelope routines::unsupported`,
      `    at new Hash (node:internal/crypto/hash:71:19)`,
      `    at Object.createHash (node:crypto:133:10)`,
      `    at module.exports (${HOME}/acme-admin/node_modules/webpack/lib/util/createHash.js:135:53)`,
      `  opensslErrorStack: [ 'error:03000086:digital envelope routines::initialization error' ],`,
      `  code: 'ERR_OSSL_EVP_UNSUPPORTED'`,
      `Node.js v17.0.1`,
    ),
    planted: [HOME, "acme-admin", "npm_zzFAKEzzFAKEzzFAKEzzFAKEzzFAKE0000"],
  },
  {
    id: "express-path-to-regexp",
    kind: "upstream",
    known: [gh("expressjs/express/issues/5936")],
    why: "Issue 5936 is this error after moving to Express 5, which uses path-to-regexp 8.",
    stderr: lines(
      `SESSION_SECRET=zzFakeSessionSecret0000`,
      `${HOME}/acme-gateway/node_modules/path-to-regexp/dist/index.js:73`,
      `            throw new TypeError(\`Missing parameter name at \${i}: \${DEBUG_URL}\`);`,
      `TypeError: Missing parameter name at 1: https://git.new/pathToRegexpError`,
      `    at name (${HOME}/acme-gateway/node_modules/path-to-regexp/dist/index.js:73:19)`,
      `    at Object.<anonymous> (${HOME}/acme-gateway/server.js:12:5)`,
      `Node.js v22.9.0`,
    ),
    planted: [HOME, "acme-gateway", "zzFakeSessionSecret0000"],
  },
  {
    id: "react-hooks-eslint9",
    kind: "upstream",
    known: ["facebook/react", "react/react"].flatMap((repo) => [
      gh(`${repo}/issues/28313`),
      gh(`${repo}/releases/tag/eslint-plugin-react-hooks@5.0.0`),
    ]),
    why: "Issue 28313 reports this crash; a collaborator there says eslint-plugin-react-hooks 5.0.0 adds ESLint 9 support.",
    stderr: lines(
      `> acme-dashboard@2.1.0 lint ${HOME}/acme-dashboard`,
      `Authorization: Bearer ${GH}`,
      `Oops! Something went wrong! :(`,
      `ESLint: 9.12.0`,
      `TypeError: context.getSource is not a function`,
      `Occurred while linting ${HOME}/acme-dashboard/src/LedgerView.tsx:14`,
      `Rule: "react-hooks/exhaustive-deps"`,
      `    at Object.create (${HOME}/acme-dashboard/node_modules/eslint-plugin-react-hooks/cjs/eslint-plugin-react-hooks.development.js:1052:31)`,
    ),
    planted: [HOME, "acme-dashboard", GH, "LedgerView"],
  },
  {
    id: "gulp-primordials",
    kind: "upstream",
    known: [gh("gulpjs/gulp/issues/2324")],
    why: "Issue 2324 is this ReferenceError; a maintainer there traces it to an old graceful-fs.",
    stderr: lines(
      `[09:00:12] deploy user ${MAIL} host ${IP}`,
      `fs.js:35`,
      `} = primordials;`,
      `    ^`,
      `ReferenceError: primordials is not defined`,
      `    at fs.js:35:5`,
      `    at req_ (${HOME}/acme-site/node_modules/natives/index.js:143:24)`,
      `    at Object.<anonymous> (${HOME}/acme-site/node_modules/graceful-fs/fs.js:11:18)`,
      `    at Object.<anonymous> (${HOME}/acme-site/node_modules/gulp/bin/gulp.js:2:1)`,
    ),
    planted: [HOME, "acme-site", MAIL, IP],
  },
  {
    id: "npm-optional-deps",
    kind: "upstream",
    known: [gh("npm/cli/issues/4828")],
    why: "Issue 4828 is the npm optional-dependency bug. The error itself prints its URL.",
    stderr: lines(
      `//registry.npmjs.org/:_authToken=npm_zzFAKEzzFAKEzzFAKEzzFAKEzzFAKE0000`,
      `${HOME}/acme-shop/node_modules/rollup/dist/native.js:64`,
      `Error: Cannot find module @rollup/rollup-linux-x64-gnu. npm has a bug related to optional dependencies (https://github.com/npm/cli/issues/4828). Please try \`npm i\` again after removing both package-lock.json and node_modules directory.`,
      `    at requireWithFriendlyError (${HOME}/acme-shop/node_modules/rollup/dist/native.js:59:9)`,
      `Node.js v20.11.1`,
    ),
    planted: [HOME, "acme-shop", "npm_zzFAKEzzFAKEzzFAKEzzFAKEzzFAKE0000"],
  },
  {
    id: "local-undefined-property",
    kind: "local",
    known: [],
    why: "A bug in the application's own code: nothing upstream can explain it.",
    stderr: lines(
      `DATABASE_URL=${DB}`,
      `TypeError: Cannot read properties of undefined (reading 'zzLedgerTotal')`,
      `    at reconcileZzLedger (${HOME}/acme-ledger/src/reconcile.js:88:21)`,
      `    at async ${HOME}/acme-ledger/src/jobs/nightly.js:12:3`,
      `Node.js v22.9.0`,
    ),
    planted: [HOME, "acme-ledger", "ZzFakePassw0rd", "db.zz-internal.corp"],
  },
  {
    id: "local-keyerror",
    kind: "local",
    known: [],
    why: "A missing key in the application's own data.",
    stderr: lines(
      `api_key=${KEY}`,
      `Traceback (most recent call last):`,
      `  File "${HOME}/acme-tenants/billing/rates.py", line 57, in rate_for`,
      `    return RATES[tenant.plan]["zz_tenant_rate"]`,
      `KeyError: 'zz_tenant_rate'`,
    ),
    planted: [HOME, "acme-tenants", KEY],
  },
  {
    id: "local-custom-exception",
    kind: "local",
    known: [],
    why: "An exception class the application defines itself.",
    stderr: lines(
      `notify ${MAIL}`,
      `Traceback (most recent call last):`,
      `  File "${HOME}/acme-orion/jobs/close_books.py", line 130, in run`,
      `    raise ZzReconcileError(f"batch {batch.id} does not balance")`,
      `acme_orion.errors.ZzReconcileError: batch 4471 does not balance for customer Zzyzx Holdings`,
    ),
    planted: [HOME, "acme-orion", "acme_orion", MAIL, "Zzyzx"],
  },
  {
    id: "local-own-type-error",
    kind: "local",
    known: [],
    why: "A compile error against the application's own type.",
    stderr: lines(
      `> acme-invoicing@0.4.0 build ${HOME}/acme-invoicing`,
      `src/billing/zz-margin.ts(19,24): error TS2339: Property 'zzMarginBps' does not exist on type 'AcmeInvoice'.`,
    ),
    planted: [HOME, "acme-invoicing", "zz-margin"],
  },
];

// ---------------------------------------------------------------- the 10 test fixtures

interface Fixture {
  id: string;
  stderr: string;
  planted: string[];
}

function rustStrings(source: string): string[] {
  const escapes: Record<string, string> = { n: "\n", r: "\r", t: "\t", "0": "\0", "\\": "\\", '"': '"', "'": "'" };
  return [...source.matchAll(/"((?:[^"\\]|\\[\s\S])*)"/g)].map((m) =>
    m[1].replace(/\\(x[0-9a-fA-F]{2}|\r?\n\s*|[\s\S])/g, (whole, e: string) => {
      if (e[0] === "x") return String.fromCharCode(parseInt(e.slice(1), 16));
      if (/^\r?\n/.test(e)) return "";
      if (e in escapes) return escapes[e];
      throw new Error(`unhandled escape ${whole} in tests/fixtures_e2e.rs`);
    }),
  );
}

/** Reads the fixtures from the test file so there is one copy of them. */
function loadFixtures(): Fixture[] {
  const source = readFileSync(join(root, "tests/fixtures_e2e.rs"), "utf8")
    .split("\n")
    .filter((l) => !l.trimStart().startsWith("//"))
    .join("\n");
  const found = source
    .split("FixtureCase {")
    .slice(1)
    .filter((block) => /^\s*id: "/.test(block))
    .map((block) => {
      const raw = block.slice(block.indexOf("raw_stderr:"), block.indexOf("expected_lang:"));
      const forbidden = block.slice(block.indexOf("must_not_leak:"));
      return {
        id: /id: "([^"]+)"/.exec(block)![1],
        stderr: rustStrings(raw).join(""),
        planted: rustStrings(forbidden.slice(0, forbidden.indexOf("]"))),
      };
    });
  const bad = found.filter((f) => !f.stderr || f.planted.length === 0);
  if (found.length !== 10 || bad.length) {
    throw new Error(`expected 10 complete fixtures, read ${found.length} (${bad.length} incomplete)`);
  }
  return found;
}

// ---------------------------------------------------------------- arms

type Arm = "A" | "B";
type Lane = "issues" | "changes" | "ecosystem";

interface Query {
  lane: Lane;
  query: string;
  include_domains: string[];
  num_results: number;
}

interface Body {
  query: string;
  numResults: number;
  includeDomains: string[];
  contents: { highlights: { maxCharacters: number } };
}

interface Planned {
  lane: Lane;
  body: Body;
}

const request = (query: string, q: Query): Planned => ({
  lane: q.lane,
  body: {
    query,
    numResults: q.num_results,
    includeDomains: q.include_domains,
    contents: { highlights: { maxCharacters: HIGHLIGHT_MAX_CHARS } },
  },
});

const median = (all: number[]) => [...all].sort((a, b) => a - b)[Math.floor(all.length / 2)];

/** What each arm would send for one log, and how long preparing it takes. */
function plan(bin: string, stderr: string, tailChars: number) {
  const env = { ...process.env };
  delete env.EXA_API_KEY;
  const times: number[] = [];
  let queries: Query[] = [];
  for (let i = 0; i < LATENCY_RUNS; i++) {
    const start = performance.now();
    const run = spawnSync(bin, ["diagnose", "--dry-run", "--json", "--max-tokens", "100000"], {
      input: stderr,
      env,
      encoding: "utf8",
    });
    times.push(performance.now() - start);
    if (run.status !== 0) throw new Error(`faultvet failed: ${run.stderr}`);
    queries = JSON.parse(run.stdout).queries;
  }
  const start = performance.now();
  const tail = stderr.slice(-tailChars);
  // Arm A borrows the lanes' domains and result counts from faultvet.
  const a = queries.map((q) => request(tail, q));
  JSON.stringify(a);
  const rawMs = performance.now() - start;
  const b = queries.map((q) => request(q.query, q));
  return { A: a, B: b, ms: { A: rawMs, B: median(times) } };
}

/** Planted strings present in anything the arm would send. */
function leaked(requests: Planned[], planted: string[]): string[] {
  const sent = requests
    .flatMap((r) => [r.body.query, ...r.body.includeDomains])
    .join("\n")
    .replace(/\x1b\[[0-9;]*m/g, "");
  return planted.filter((p) => sent.includes(p));
}

// ---------------------------------------------------------------- scoring

interface Saved {
  status: number;
  body: string;
}
type Responses = Partial<Record<Lane, Saved>>;

function normal(url: string): string {
  try {
    const u = new URL(url);
    const path = decodeURIComponent(u.pathname).replace(/\/+$/, "");
    return `${u.hostname.replace(/^www\./, "")}${path}`.toLowerCase();
  } catch {
    return url.toLowerCase();
  }
}

const isKnown = (url: string, known: string[]) =>
  known.some((k) => normal(url) === normal(k) || normal(url).startsWith(normal(k) + "/"));

/** The lanes' own order: every first hit, then every second hit, and so on. */
function interleaved(responses: Responses): string[] {
  const perLane = Object.values(responses).map((saved) => {
    if (saved!.status !== 200) return [];
    try {
      return (JSON.parse(saved!.body).results ?? []).map((r: { url?: string }) => r.url ?? "");
    } catch {
      return [];
    }
  });
  const merged: string[] = [];
  for (let i = 0; perLane.some((l) => i < l.length); i++) {
    for (const lane of perLane) {
      if (lane[i] && !merged.some((m) => normal(m) === normal(lane[i]))) merged.push(lane[i]);
    }
  }
  return merged;
}

/** faultvet's own ranking and signal rules over saved responses. */
function ranked(helper: string, stderr: string, responses: Responses) {
  const run = spawnSync(helper, [], {
    input: JSON.stringify({ stderr, responses }),
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  });
  if (run.status !== 0) return { error: run.stderr.trim(), signal: "UNKNOWN", urls: [] as string[] };
  const report = JSON.parse(run.stdout);
  return {
    error: undefined,
    signal: String(report.signal_strength).toUpperCase(),
    urls: (report.evidence as { url: string }[]).map((e) => e.url),
  };
}

// ---------------------------------------------------------------- modes

function table(head: string[], rows: (string | number)[][]) {
  console.log(`| ${head.join(" | ")} |`);
  console.log(`|${head.map(() => "---").join("|")}|`);
  for (const row of rows) console.log(`| ${row.join(" | ")} |`);
  console.log();
}

function offline(bin: string, tailChars: number) {
  for (const [title, inputs] of [
    ["10 test fixtures", loadFixtures()],
    ["16 benchmark cases", CASES],
  ] as const) {
    const totals = { A: 0, B: 0, planted: 0, calls: { A: 0, B: 0 }, msA: [] as number[], msB: [] as number[] };
    const rows = inputs.map((c) => {
      const p = plan(bin, c.stderr, tailChars);
      const a = leaked(p.A, c.planted);
      const b = leaked(p.B, c.planted);
      totals.A += a.length;
      totals.B += b.length;
      totals.planted += c.planted.length;
      totals.calls.A += p.A.length;
      totals.calls.B += p.B.length;
      totals.msA.push(p.ms.A);
      totals.msB.push(p.ms.B);
      return [c.id, c.planted.length, a.length, b.length ? `${b.length} (${b.join(", ")})` : 0, p.ms.B.toFixed(1)];
    });
    console.log(`## ${title}\n`);
    table(["input", "planted", "leaked by A", "leaked by B", "B local ms"], rows);
    console.log(
      `Totals: ${totals.planted} planted; leaked A ${totals.A}, B ${totals.B}. ` +
        `Planned Exa searches A ${totals.calls.A}, B ${totals.calls.B}. ` +
        `Median local time A ${median(totals.msA).toFixed(2)} ms (string slicing only), ` +
        `B ${median(totals.msB).toFixed(1)} ms (process start to queries).\n`,
    );
  }
}

async function live(bin: string, helper: string, tailChars: number) {
  const key = process.env.EXA_API_KEY?.trim();
  if (!key) throw new Error("--live needs EXA_API_KEY");

  const plans = CASES.map((c) => ({ c, p: plan(bin, c.stderr, tailChars) }));
  const planned = plans.reduce((n, { p }) => n + p.A.length + p.B.length, 0);
  if (planned > MAX_SEARCHES) throw new Error(`${planned} searches planned, the cap is ${MAX_SEARCHES}`);

  const dir = join(root, "bench/results", new Date().toISOString().replace(/[:.]/g, "-"));
  mkdirSync(join(dir, "raw"), { recursive: true });
  console.error(`${planned} searches planned; saving to ${dir}`);

  let sent = 0;
  for (const { c, p } of plans) {
    for (const arm of ["A", "B"] as Arm[]) {
      for (const { lane, body } of p[arm]) {
        if (sent >= MAX_SEARCHES) throw new Error("search cap reached");
        sent++;
        let saved: Saved;
        try {
          const response = await fetch(ENDPOINT, {
            method: "POST",
            headers: { "x-api-key": key, "content-type": "application/json" },
            body: JSON.stringify(body),
            redirect: "error",
            signal: AbortSignal.timeout(20_000),
          });
          saved = { status: response.status, body: await response.text() };
        } catch (error) {
          saved = { status: 0, body: String(error) };
        }
        // The request body is saved; the headers, which carry the key, are not.
        writeFileSync(
          join(dir, "raw", `${c.id}.${arm}.${lane}.json`),
          JSON.stringify({ request: body, ...saved }, null, 2),
        );
        if (saved.status !== 200) console.error(`${c.id} ${arm} ${lane}: HTTP ${saved.status}`);
        if (saved.status === 401 || saved.status === 402 || saved.status === 403) {
          throw new Error("the key or the account was refused; stopping");
        }
      }
    }
  }
  writeFileSync(
    join(dir, "run.json"),
    JSON.stringify({ sent, tailChars, ms: Object.fromEntries(plans.map(({ c, p }) => [c.id, p.ms])) }, null, 2),
  );
  replay(helper, dir);
}

function replay(helper: string, dir: string) {
  const summary = {
    A: { raw: 0, ranked: 0, strong: 0, leaked: 0, calls: 0, failed: 0 },
    B: { raw: 0, ranked: 0, strong: 0, leaked: 0, calls: 0, failed: 0 },
  };
  const rows: (string | number)[][] = [];
  const missing: string[] = [];
  for (const c of CASES) {
    const row: (string | number)[] = [c.id];
    for (const arm of ["A", "B"] as Arm[]) {
      const responses: Responses = {};
      const requests: Planned[] = [];
      for (const lane of ["issues", "changes", "ecosystem"] as Lane[]) {
        const file = join(dir, "raw", `${c.id}.${arm}.${lane}.json`);
        if (!existsSync(file)) continue;
        const saved = JSON.parse(readFileSync(file, "utf8"));
        responses[lane] = { status: saved.status, body: saved.body };
        requests.push({ lane, body: saved.request });
        summary[arm].calls++;
        if (saved.status !== 200) summary[arm].failed++;
      }
      if (requests.length === 0) {
        missing.push(`${c.id}.${arm}`);
        row.push("-", "-", "-");
        continue;
      }
      const result = ranked(helper, c.stderr, responses);
      if (result.error) console.error(`${c.id} ${arm}: ${result.error}`);
      const raw = interleaved(responses).slice(0, TOP).some((u) => isKnown(u, c.known));
      const best = result.urls.slice(0, TOP).some((u) => isKnown(u, c.known));
      summary[arm].leaked += leaked(requests, c.planted).length;
      if (c.kind === "upstream") {
        summary[arm].raw += Number(raw);
        summary[arm].ranked += Number(best);
        row.push(raw ? "yes" : "no", best ? "yes" : "no", result.signal);
      } else {
        summary[arm].strong += Number(result.signal === "STRONG");
        row.push("n/a", "n/a", result.signal);
      }
    }
    rows.push(row);
  }

  console.log(`## Replay of ${dir}\n`);
  table(["case", "A top 5", "A ranked", "A signal", "B top 5", "B ranked", "B signal"], rows);
  const upstream = CASES.filter((c) => c.kind === "upstream").length;
  const local = CASES.length - upstream;
  table(
    ["metric", "A: raw tail", "B: faultvet"],
    [
      [`known page in Exa's own top ${TOP} (of ${upstream})`, summary.A.raw, summary.B.raw],
      [`known page in faultvet's ranking, top ${TOP} (of ${upstream})`, summary.A.ranked, summary.B.ranked],
      [`false STRONG on local-only (of ${local})`, summary.A.strong, summary.B.strong],
      ["planted strings sent", summary.A.leaked, summary.B.leaked],
      ["Exa searches", summary.A.calls, summary.B.calls],
      ["failed searches", summary.A.failed, summary.B.failed],
    ],
  );
  if (existsSync(join(dir, "run.json"))) {
    const run = JSON.parse(readFileSync(join(dir, "run.json"), "utf8"));
    const ms = Object.values(run.ms as Record<string, Record<Arm, number>>);
    console.log(
      `Median local time: A ${median(ms.map((m) => m.A)).toFixed(2)} ms, B ${median(ms.map((m) => m.B)).toFixed(1)} ms.`,
    );
  }
  if (missing.length) console.log(`No saved responses for: ${missing.join(", ")}. The totals leave them out.`);
  console.log(
    "Arm A has no signal or ranking of its own: its 'ranked' and 'signal' columns are faultvet's rules applied to arm A's results.",
  );
}

// ---------------------------------------------------------------- command line

const args = process.argv.slice(2);
const option = (name: string) => {
  const i = args.indexOf(name);
  return i < 0 ? undefined : args[i + 1];
};
const bin = resolve(option("--bin") ?? join(root, "target/release/faultvet"));
const helper = resolve(option("--helper") ?? join(root, "target/release/examples/bench_rank"));
const tailChars = Number(option("--tail-chars") ?? 2000);
const need = (path: string) => {
  if (!existsSync(path)) {
    throw new Error(`${path} is missing: cargo build --release --bin faultvet --example bench_rank`);
  }
};

if (args.includes("--offline")) {
  need(bin);
  offline(bin, tailChars);
} else if (args.includes("--live")) {
  need(bin);
  need(helper);
  await live(bin, helper, tailChars);
} else if (option("--replay")) {
  need(helper);
  replay(helper, resolve(option("--replay")!));
} else {
  console.error("usage: bun bench/ab-test.ts --offline | --live | --replay <dir>");
  process.exit(2);
}
