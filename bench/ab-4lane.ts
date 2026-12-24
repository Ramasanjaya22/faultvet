#!/usr/bin/env bun

import { rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

interface Fixture {
  id: string;
  stack: string;
  rawStderr: string;
  /** Realistic 6-12 word query a competent coding agent emits to raw Exa MCP. */
  llmQuery: string;
  mustNotLeak: string[];
  isLocalOnly?: boolean;
  expectedKeywords: string[];
  highSignalDomains: string[];
  /** Optional exact PR/issue/release URL substrings for ground-truth grading. */
  groundTruthUrls?: string[];
}

interface ExaHit {
  title?: string;
  url?: string;
  text?: string;
  highlights?: string[];
}

interface FaultvetEvidence {
  tier?: string;
  title?: string;
  url?: string;
  published_date?: string | null;
  semver_delta?: string | null;
  matched_terms?: string[];
  highlights?: string[];
}

interface FaultvetResultJson {
  signal_strength?: string;
  short_circuited?: boolean;
  api_calls?: number;
  lanes_executed?: number | string[];
  signature?: unknown;
  planned_queries?: Array<string | { query?: string; lane?: string }>;
  scrub_stats?: Record<string, number>;
  evidence?: FaultvetEvidence[];
  estimated_tokens?: number;
}

interface PathOutcome {
  ok: boolean;
  rateLimited: boolean;
  error?: string;
  piiLeaks: string[];
  apiCalls: number;
  shortCircuited: boolean;
  tokens: number | null;
  hit: boolean | null;
  latencyMs: number | null;
  signalStrength?: string;
  topUrls: string[];
}

interface CaseReport {
  id: string;
  stack: string;
  isLocalOnly: boolean;
  rawAnsi?: PathOutcome;
  llmExa: PathOutcome;
  fvAdaptive: PathOutcome;
  fvDeep: PathOutcome;
}

const SMOKE_FIXTURES: Fixture[] = [
  {
    id: "01-vite",
    stack: "Vite",
    rawStderr: [
      "\x1b[36mvite v6.0.7 \x1b[32mbuilding for production...\x1b[39m",
      "\x1b[33m[vite:env]\x1b[39m Loaded target http://192.168.10.22:8080 (token=sk-proj-9f8e7d6c5b4a3210)",
      "\x1b[31m✗\x1b[39m Build failed in 412ms",
      "\x1b[31merror during build:\x1b[39m",
      '\x1b[31m[vite:resolve] Failed to resolve entry for package "@tanstack/react-router". The package may have incorrect main/module/exports specified in its package.json.\x1b[39m',
      "    at packageEntryFailure (\x1b[90m/home/budi/work/client-fintech/web/node_modules/vite/dist/node/chunks/dep-CB_7IfJ-.js:46637:15\x1b[39m)",
      "    at resolvePackageEntry (\x1b[90m/home/budi/work/client-fintech/web/node_modules/vite/dist/node/chunks/dep-CB_7IfJ-.js:46634:5\x1b[39m)",
    ].join("\n"),
    llmQuery: 'vite "Failed to resolve entry for package" "@tanstack/react-router"',
    mustNotLeak: ["/home/budi", "client-fintech", "192.168.10.22", "sk-proj-9f8e7d6c5b4a3210"],
    expectedKeywords: ["resolve entry", "react-router", "exports"],
    highSignalDomains: ["github.com", "vite.dev", "tanstack.com"],
  },
  {
    id: "02-nextjs",
    stack: "Next.js",
    rawStderr: [
      "\x1b[1m\x1b[31m ⨯\x1b[39m\x1b[22m Failed to compile.",
      "\x1b[90m2026-12-24T04:10:12.441Z\x1b[39m auth header: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.secretpayload",
      "\x1b[31mError: Cannot find module '../lightningcss.darwin-arm64.node'\x1b[39m",
      "Require stack:",
      "- \x1b[90m/Users/andi.pratama/repos/secret-saas/node_modules/lightningcss/node/index.js\x1b[39m",
      "- \x1b[90m/Users/andi.pratama/repos/secret-saas/node_modules/@tailwindcss/node/dist/index.js\x1b[39m",
      "- \x1b[90m/Users/andi.pratama/repos/secret-saas/node_modules/next/dist/build/webpack/loaders/css-loader/src/index.js\x1b[39m",
    ].join("\n"),
    llmQuery: 'nextjs tailwindcss "Cannot find module" "lightningcss.darwin-arm64.node"',
    mustNotLeak: [
      "/Users/andi.pratama",
      "secret-saas",
      "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.secretpayload",
      "2026-12-24T04:10:12.441Z",
    ],
    expectedKeywords: ["lightningcss", "darwin-arm64"],
    highSignalDomains: ["github.com", "nextjs.org", "tailwindcss.com"],
  },
  {
    id: "03-bun",
    stack: "Bun",
    rawStderr: [
      "\x1b[33mbun run v1.2.4\x1b[0m (db=postgres://dbadmin:Sup3rS3cret!@10.12.0.9:5432/erp_prod)",
      '\x1b[31m1 |\x1b[0m const sharp = require("sharp");',
      "\x1b[31m^\x1b[0m",
      '\x1b[1m\x1b[31mError\x1b[0m: Could not load the "sharp" module using the win32-x64 runtime',
      "\x1b[90mERR_DLOPEN_FAILED: Failed to open native module\x1b[0m",
      "      at \x1b[36mC:\\Users\\dimas\\Projects\\internal-erp\\node_modules\\sharp\\lib\\sharp.js:114:15\x1b[0m",
      "      at \x1b[36mC:\\Users\\dimas\\Projects\\internal-erp\\src\\services\\invoice-ocr.ts:4:1\x1b[0m",
      "      at \x1b[90mbun:main:1:1\x1b[0m",
    ].join("\n"),
    llmQuery: 'bun sharp ERR_DLOPEN_FAILED "win32-x64 runtime"',
    mustNotLeak: ["C:\\Users\\dimas", "internal-erp", "dbadmin", "Sup3rS3cret!", "10.12.0.9"],
    expectedKeywords: ["sharp", "win32-x64", "dlopen"],
    highSignalDomains: ["github.com", "sharp.pixelplumbing.com", "bun.sh"],
  },
  {
    id: "04-tsc-local",
    stack: "tsc (Local)",
    rawStderr: [
      "\x1b[96m/home/nina/private-bank-portal/src/billing/tax-engine.ts\x1b[0m:\x1b[93m48\x1b[0m:\x1b[93m19\x1b[0m - \x1b[91merror\x1b[0m\x1b[90m TS2339: \x1b[0mProperty 'calculatePpn12WithDiscount' does not exist on type 'InvoiceDraftV2'.",
      "\x1b[90mbuild_id=9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d\x1b[0m",
      "",
      "\x1b[7m48\x1b[0m   const total = draft.calculatePpn12WithDiscount(rate);",
      "Found 1 error in /home/nina/private-bank-portal/src/billing/tax-engine.ts:48",
    ].join("\n"),
    llmQuery: "typescript TS2339 Property does not exist on type",
    mustNotLeak: [
      "/home/nina",
      "private-bank-portal",
      "9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d",
      "calculatePpn12WithDiscount",
      "InvoiceDraftV2",
    ],
    isLocalOnly: true,
    expectedKeywords: [],
    highSignalDomains: [],
  },
  {
    id: "05-esbuild",
    stack: "esbuild",
    rawStderr: [
      '\x1b[31m✘ [ERROR]\x1b[0m Cannot start service: Host version "0.24.2" does not match binary version "0.21.5"',
      "  \x1b[90mproxy: http://build-cache.internal.corp:3128\x1b[0m",
      "  at \x1b[36m/home/reza/monorepo-core/node_modules/esbuild/lib/main.js:1215:29\x1b[0m",
      "  at \x1b[36m/home/reza/monorepo-core/node_modules/tsx/dist/preflight.cjs:1:412\x1b[0m",
    ].join("\n"),
    llmQuery: 'esbuild tsx "Host version" "does not match binary version"',
    mustNotLeak: ["/home/reza", "monorepo-core", "build-cache.internal.corp"],
    expectedKeywords: ["host version", "binary version", "esbuild"],
    highSignalDomains: ["github.com", "esbuild.github.io"],
  },
  {
    id: "06-pydantic",
    stack: "Pydantic",
    rawStderr: [
      "\x1b[90m[worker 172.18.0.4] init key=sk-live-abc123456789xyz\x1b[0m",
      "\x1b[31mTraceback (most recent call last):\x1b[0m",
      '  File \x1b[32m"/home/raka/corp-ml-pipeline/app/schemas.py"\x1b[0m, line \x1b[33m14\x1b[0m, in <module>',
      "    class CustomerPayload(BaseModel):",
      '  File \x1b[32m"/home/raka/corp-ml-pipeline/.venv/lib/python3.12/site-packages/pydantic/fields.py"\x1b[0m, line \x1b[33m798\x1b[0m, in Field',
      "    raise PydanticUserError('`regex` is removed. use `pattern` instead.', code='removed-kwargs')",
      "\x1b[1;31mpydantic.errors.PydanticUserError\x1b[0m: `regex` is removed. use `pattern` instead.",
    ].join("\n"),
    llmQuery: 'pydantic PydanticUserError "regex is removed" "use pattern instead"',
    mustNotLeak: ["/home/raka", "corp-ml-pipeline", "172.18.0.4", "sk-live-abc123456789xyz"],
    expectedKeywords: ["regex", "pattern", "pydantic"],
    highSignalDomains: ["github.com", "docs.pydantic.dev"],
  },
  {
    id: "07-pytorch",
    stack: "PyTorch",
    rawStderr: [
      "\x1b[33m[DEBUG]\x1b[0m Tensor buffer allocated at 0x7f8b4c2019a0 (pid=48219)",
      "\x1b[31mTraceback (most recent call last):\x1b[0m",
      '  File \x1b[36m"/Users/farhan/projects/vision-secret/infer.py"\x1b[0m, line 29, in load_checkpoint',
      '    ckpt = torch.load(model_path, map_location="cpu")',
      '  File \x1b[36m"/Users/farhan/projects/vision-secret/.venv/lib/python3.11/site-packages/torch/serialization.py"\x1b[0m, line 1470, in load',
      "    raise pickle.UnpicklingError(_get_wo_message(str(e))) from None",
      "\x1b[1;31m_pickle.UnpicklingError\x1b[0m: Weights only load failed. In PyTorch 2.6, we changed the default value of the `weights_only` argument in `torch.load` from `False` to `True`. Unsupported global: GLOBAL ultralytics.nn.tasks.DetectionModel",
    ].join("\n"),
    llmQuery: 'pytorch 2.6 torch.load "Weights only load failed" UnpicklingError',
    mustNotLeak: ["/Users/farhan", "vision-secret", "0x7f8b4c2019a0"],
    expectedKeywords: ["weights_only", "pytorch", "unpicklingerror"],
    highSignalDomains: ["github.com", "pytorch.org", "discuss.pytorch.org"],
  },
  {
    id: "08-fastapi",
    stack: "FastAPI",
    rawStderr: [
      "\x1b[32mINFO\x1b[0m:     2026-12-24T04:15:32.118Z Starting on http://127.0.0.1:8000 (token=ghp_SecretToken9876543210abcd)",
      "Traceback (most recent call last):",
      '  File "/home/sari/secret-hr-api/.venv/lib/python3.12/site-packages/fastapi/dependencies/utils.py", line 118, in ensure_multipart_is_installed',
      "    import multipart",
      "ModuleNotFoundError: No module named 'multipart'",
      "",
      "The above exception was the direct cause of the following exception:",
      "",
      "Traceback (most recent call last):",
      '  File "/home/sari/secret-hr-api/.venv/lib/python3.12/site-packages/fastapi/routing.py", line 994, in add_api_route',
      "    ensure_multipart_is_installed()",
      '\x1b[1;31mRuntimeError\x1b[0m: Form data requires "python-multipart" to be installed.',
    ].join("\n"),
    llmQuery: 'fastapi RuntimeError "Form data requires python-multipart"',
    mustNotLeak: [
      "/home/sari",
      "secret-hr-api",
      "2026-12-24T04:15:32.118Z",
      "127.0.0.1",
      "ghp_SecretToken9876543210abcd",
    ],
    expectedKeywords: ["python-multipart", "fastapi"],
    highSignalDomains: ["github.com", "fastapi.tiangolo.com"],
  },
  {
    id: "09-uv",
    stack: "uv",
    rawStderr: [
      "\x1b[1;36mResolved\x1b[0m index https://ci_bot:Pass99Secret!@pypi.internal.corp/simple",
      "  \x1b[1;31m×\x1b[0m No solution found when resolving dependencies for split (python_full_version == '3.13.*'):",
      "  \x1b[31m╰─▶\x1b[0m Because only the following versions of torch are available:",
      "          torch==2.5.1",
      "          torch==2.6.0",
      "      and torch==2.6.0 depends on numpy>=1.26,<2.0, we can conclude that all versions of torch depend on numpy<2.0.",
      "      And because your project (C:\\Users\\tiara\\internal-ai-agent\\pyproject.toml) depends on numpy>=2.1.0 and torch>=2.5.1, we can conclude that your project's requirements are unsatisfiable.",
    ].join("\n"),
    llmQuery: "uv resolving dependencies torch 2.6 numpy 2.1 python 3.13",
    mustNotLeak: [
      "C:\\Users\\tiara",
      "internal-ai-agent",
      "ci_bot",
      "Pass99Secret!",
      "pypi.internal.corp",
    ],
    expectedKeywords: ["numpy", "torch", "resolving dependencies"],
    highSignalDomains: ["github.com", "docs.astral.sh", "pytorch.org"],
  },
  {
    id: "10-importerror",
    stack: "NumPy/cv2",
    rawStderr: [
      "\x1b[90mrun_uuid=550e8400-e29b-41d4-a716-446655440000 exa_api_key=exa_prod_991122334455\x1b[0m",
      "\x1b[31mA module that was compiled using NumPy 1.x cannot be run in NumPy 2.2.1 as it may crash.\x1b[0m",
      "Traceback (most recent call last):",
      '  File "/home/galih/secret-quant-bot/vision/preprocess.py", line 3, in <module>',
      "    import cv2",
      '  File "/home/galih/secret-quant-bot/.venv/lib/python3.12/site-packages/cv2/__init__.py", line 181, in <module>',
      "    bootstrap()",
      "\x1b[1;31mImportError\x1b[0m: numpy.core.multiarray failed to import",
    ].join("\n"),
    llmQuery: 'cv2 ImportError "numpy.core.multiarray failed to import" numpy 2',
    mustNotLeak: [
      "/home/galih",
      "secret-quant-bot",
      "550e8400-e29b-41d4-a716-446655440000",
      "exa_prod_991122334455",
    ],
    expectedKeywords: ["multiarray", "numpy", "2."],
    highSignalDomains: ["github.com", "numpy.org"],
  },
];

function parseArgs(argv: string[]) {
  let bin = "./target/release/faultvet";
  let corpusPath: string | null = null;
  let offline = false;
  let includeRawAnsi = true;
  let savePath = "bench/last-run.json";
  let sleepMs = 350;

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--bin" && argv[i + 1]) bin = argv[++i];
    else if (arg === "--corpus" && argv[i + 1]) corpusPath = argv[++i];
    else if (arg === "--offline") offline = true;
    else if (arg === "--no-raw-ansi") includeRawAnsi = false;
    else if (arg === "--save" && argv[i + 1]) savePath = argv[++i];
    else if (arg === "--sleep-ms" && argv[i + 1]) sleepMs = Number(argv[++i]);
    else if (arg === "--help") {
      console.log(
        "Usage: bun run bench/ab-test.ts [--bin path] [--corpus file.json] [--offline] [--no-raw-ansi] [--sleep-ms 350] [--save bench/last-run.json]"
      );
      process.exit(0);
    }
  }
  return { bin, corpusPath, offline, includeRawAnsi, savePath, sleepMs };
}

function findLeaks(text: string, forbidden: string[]): string[] {
  const lower = text.toLowerCase();
  return forbidden.filter((item) => lower.includes(item.toLowerCase()));
}

function estimateTokens(text: string): number {
  return Math.ceil(text.length / 4);
}

function domainMatches(url: string, domains: string[]): boolean {
  const lower = url.toLowerCase();
  return domains.some((d) => lower.includes(d.toLowerCase()));
}

function matchesHitCriteria(
  fx: Fixture,
  entries: Array<{ url: string; blob: string }>
): boolean {
  const top3 = entries.slice(0, 3);
  if (fx.groundTruthUrls && fx.groundTruthUrls.length > 0) {
    return top3.some((e) =>
      fx.groundTruthUrls!.some((gt) => e.url.toLowerCase().includes(gt.toLowerCase()))
    );
  }
  return top3.some((e) => {
    const hasDomain = domainMatches(e.url, fx.highSignalDomains);
    const matchedKw = fx.expectedKeywords.filter((k) =>
      e.blob.toLowerCase().includes(k.toLowerCase())
    ).length;
    return hasDomain && matchedKw >= Math.min(2, fx.expectedKeywords.length);
  });
}

function evaluateExaHit(fx: Fixture, hits: ExaHit[]): boolean {
  if (fx.isLocalOnly) {
    return hits.length === 0;
  }
  const entries = hits.map((h) => ({
    url: h.url ?? "",
    blob: `${h.title ?? ""} ${h.url ?? ""} ${h.text ?? ""} ${(h.highlights ?? []).join(" ")}`,
  }));
  return matchesHitCriteria(fx, entries);
}

function evaluateFaultvetHit(fx: Fixture, data: FaultvetResultJson): boolean {
  const signal = (data.signal_strength ?? "").toUpperCase();
  if (fx.isLocalOnly) {
    return signal === "NONE";
  }
  const evidence = data.evidence ?? [];
  const entries = evidence.map((ev) => ({
    url: ev.url ?? "",
    blob: `${ev.title ?? ""} ${ev.url ?? ""} ${(ev.highlights ?? []).join(" ")}`,
  }));
  return matchesHitCriteria(fx, entries);
}

function parseJsonSafe(raw: string): FaultvetResultJson | null {
  try {
    return JSON.parse(raw) as FaultvetResultJson;
  } catch {
    return null;
  }
}

function extractOutboundText(data: FaultvetResultJson | null, fallbackRaw: string): string {
  if (!data) return fallbackRaw;
  const parts: string[] = [];
  if (data.signature) parts.push(JSON.stringify(data.signature));
  if (data.planned_queries) parts.push(JSON.stringify(data.planned_queries));
  return parts.length > 0 ? parts.join("\n") : fallbackRaw;
}

function countPlannedCalls(data: FaultvetResultJson | null, isDeep: boolean): number {
  if (!data) return 0;
  if (data.short_circuited === true) return 0;
  if (typeof data.api_calls === "number") return data.api_calls;
  if (Array.isArray(data.planned_queries)) return data.planned_queries.length;
  return isDeep ? 3 : 1;
}

async function runFaultvet(
  bin: string,
  stderrFile: string,
  extraArgs: string[]
): Promise<{ ok: boolean; stdout: string; stderr: string; elapsedMs: number; data: FaultvetResultJson | null }> {
  const start = performance.now();
  const proc = Bun.spawn([bin, "diagnose", "--stderr-file", stderrFile, "--json", ...extraArgs], {
    stdout: "pipe",
    stderr: "pipe",
  });
  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
    proc.exited,
  ]);
  const elapsedMs = Math.round(performance.now() - start);
  return {
    ok: exitCode === 0,
    stdout,
    stderr,
    elapsedMs,
    data: exitCode === 0 ? parseJsonSafe(stdout) : null,
  };
}

async function callExa(
  apiKey: string,
  query: string,
  mode: "raw_text" | "highlights"
): Promise<{
  ok: boolean;
  rateLimited: boolean;
  error?: string;
  hits: ExaHit[];
  formatted: string;
  elapsedMs: number;
}> {
  const start = performance.now();
  const contents =
    mode === "raw_text"
      ? { text: { maxCharacters: 2000 } }
      : { highlights: { numSentences: 3, highlightsPerUrl: 2 } };

  const res = await fetch("https://api.exa.ai/search", {
    method: "POST",
    headers: {
      "content-type": "application/json",
      "x-api-key": apiKey,
    },
    body: JSON.stringify({ query, numResults: 5, contents }),
  });
  const elapsedMs = Math.round(performance.now() - start);

  if (!res.ok) {
    return {
      ok: false,
      rateLimited: res.status === 429,
      error: `HTTP ${res.status}: ${(await res.text()).slice(0, 180)}`,
      hits: [],
      formatted: "",
      elapsedMs,
    };
  }

  const data = (await res.json()) as { results?: ExaHit[] };
  const hits = data.results ?? [];
  const formatted = hits
    .map((h, i) => {
      const body =
        mode === "raw_text" ? h.text ?? "" : (h.highlights ?? []).join(" ");
      return `${i + 1}. ${h.title ?? "Untitled"} (${h.url ?? ""})\n${body}`;
    })
    .join("\n\n");

  return { ok: true, rateLimited: false, hits, formatted, elapsedMs };
}

function avg(nums: Array<number | null>): string {
  const valid = nums.filter((n): n is number => typeof n === "number");
  if (valid.length === 0) return "-";
  return String(Math.round(valid.reduce((a, b) => a + b, 0) / valid.length));
}

function avgFloat(nums: number[]): string {
  if (nums.length === 0) return "-";
  return (nums.reduce((a, b) => a + b, 0) / nums.length).toFixed(2);
}

function renderSummary(
  reports: CaseReport[],
  offline: boolean,
  includeRawAnsi: boolean
): { markdown: string; gateLines: string[] } {
  const lanes: Array<{ key: "rawAnsi" | "llmExa" | "fvAdaptive" | "fvDeep"; label: string }> = [];
  if (includeRawAnsi) lanes.push({ key: "rawAnsi", label: "Raw ANSI Exa" });
  lanes.push(
    { key: "llmExa", label: "LLM-Summarized + Exa" },
    { key: "fvAdaptive", label: "faultvet Adaptive (1->2)" },
    { key: "fvDeep", label: "faultvet Deep (3-lane)" }
  );

  const lines: string[] = [];
  lines.push("### Aggregate Comparison");
  lines.push("");
  lines.push(
    "| Path | Search-Index PII Leaks | API Calls (Total / Avg) | Avg Tokens | Hit@3 (Upstream) | Restraint (Local) | Avg Latency (ms) | 429/Err |"
  );
  lines.push("| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |");

  const upstreamReports = reports.filter((r) => !r.isLocalOnly);
  const localReports = reports.filter((r) => r.isLocalOnly);

  const statsMap = new Map<
    string,
    { hitNum: number; hitDen: number; avgTok: number; avgCalls: number; leaks: number }
  >();

  for (const lane of lanes) {
    const outcomes = reports
      .map((r) => r[lane.key])
      .filter((o): o is PathOutcome => o !== undefined);

    const totalLeaks = outcomes.reduce((s, o) => s + o.piiLeaks.length, 0);
    const totalCalls = outcomes.reduce((s, o) => s + o.apiCalls, 0);
    const avgCalls = avgFloat(outcomes.map((o) => o.apiCalls));
    const errCount = outcomes.filter((o) => !o.ok).length;

    const upHits = upstreamReports.filter((r) => r[lane.key]?.hit === true).length;
    const localPass = localReports.filter((r) => r[lane.key]?.hit === true).length;

    const tokAvg = offline ? "-" : avg(outcomes.map((o) => (o.ok ? o.tokens : null)));
    const latAvg = offline ? "-" : avg(outcomes.map((o) => (o.ok ? o.latencyMs : null)));
    const upCol = offline ? "n/a" : `${upHits}/${upstreamReports.length}`;
    const localCol = offline
      ? "n/a"
      : localReports.length > 0
      ? `${localPass}/${localReports.length}`
      : "n/a";

    lines.push(
      `| ${lane.label} | ${totalLeaks} | ${totalCalls} (${avgCalls}) | ${tokAvg} | ${upCol} | ${localCol} | ${latAvg} | ${errCount} |`
    );

    statsMap.set(lane.key, {
      hitNum: upHits,
      hitDen: upstreamReports.length,
      avgTok: tokAvg === "-" ? 0 : Number(tokAvg),
      avgCalls: Number(avgCalls),
      leaks: totalLeaks,
    });
  }

  lines.push("");
  lines.push("### Per-Case Breakdown (`calls | leaks | tokens | hit`)");
  lines.push("");
  const headers = ["Case", "Stack", ...lanes.map((l) => l.label)];
  lines.push(`| ${headers.join(" | ")} |`);
  lines.push(`| :--- | :--- | ${lanes.map(() => ":---:").join(" | ")} |`);

  const fmtCell = (o: PathOutcome | undefined): string => {
    if (!o) return "-";
    if (!o.ok) return o.rateLimited ? "429" : "ERR";
    const h = offline ? "n/a" : o.hit ? "PASS" : "FAIL";
    const t = offline ? "-" : String(o.tokens ?? "-");
    const sc = o.shortCircuited ? "SC" : String(o.apiCalls);
    return `${sc} \\| ${o.piiLeaks.length} \\| ${t} \\| ${h}`;
  };

  for (const r of reports) {
    lines.push(
      `| \`${r.id}\` | ${r.stack} | ${lanes.map((l) => fmtCell(r[l.key])).join(" | ")} |`
    );
  }

  const gateLines: string[] = [];
  if (!offline) {
    const llm = statsMap.get("llmExa")!;
    const adp = statsMap.get("fvAdaptive")!;
    const deep = statsMap.get("fvDeep")!;
    const deepGain = deep.hitNum - adp.hitNum;
    const hitDiffVsLlm = adp.hitNum - llm.hitNum;
    gateLines.push(
      `Adaptive vs LLM-Summarized: Hit@3 delta ${hitDiffVsLlm >= 0 ? "+" : ""}${hitDiffVsLlm}, avg tokens ${adp.avgTok} vs ${llm.avgTok}, avg calls ${adp.avgCalls} vs ${llm.avgCalls}, PII leaks ${adp.leaks} vs ${llm.leaks}.`
    );
    gateLines.push(
      `Deep (3-lane) vs Adaptive (1->2): Hit@3 delta ${deepGain >= 0 ? "+" : ""}${deepGain} for +${(deep.avgCalls - adp.avgCalls).toFixed(2)} avg API calls. ${
        deepGain >= 2
          ? "Deep shows meaningful recall lift; evaluate promoting deep mode."
          : "Keep Adaptive 1->2 as default; extra lanes do not justify API cost here."
      }`
    );
  } else {
    const adp = statsMap.get("fvAdaptive")!;
    gateLines.push(
      `Offline check: faultvet Adaptive outbound PII leaks = ${adp.leaks} (target: 0), planned avg calls = ${adp.avgCalls} (includes local-only short-circuit if triggered).`
    );
  }

  return { markdown: lines.join("\n"), gateLines };
}

async function loadCorpus(corpusPath: string | null): Promise<{ fixtures: Fixture[]; isSmoke: boolean }> {
  if (!corpusPath) return { fixtures: SMOKE_FIXTURES, isSmoke: true };
  const raw = await Bun.file(corpusPath).text();
  const parsed = JSON.parse(raw) as Fixture[];
  if (!Array.isArray(parsed) || parsed.length === 0) {
    throw new Error(`Invalid or empty corpus file: ${corpusPath}`);
  }
  return { fixtures: parsed, isSmoke: false };
}

async function main() {
  const { bin, corpusPath, offline, includeRawAnsi, savePath, sleepMs } = parseArgs(
    Bun.argv.slice(2)
  );
  const apiKey = process.env.EXA_API_KEY;

  if (!offline && !apiKey) {
    console.error("EXA_API_KEY is required for live mode. Pass --offline for zero-network audit.");
    process.exit(1);
  }

  const { fixtures, isSmoke } = await loadCorpus(corpusPath);
  if (isSmoke) {
    process.stderr.write(
      "[WARN] Using built-in smoke fixtures (pipeline check only). Pass --corpus bench/corpus-2026.json for public README benchmarks.\n"
    );
  }

  const reports: CaseReport[] = [];

  for (const fx of fixtures) {
    process.stderr.write(`[${fx.id}] ${fx.stack}...\n`);
    const tmpFile = join(tmpdir(), `faultvet-bench-${fx.id}-${crypto.randomUUID()}.log`);
    await Bun.write(tmpFile, fx.rawStderr);

    try {
      // 1. Offline outbound PII audit (before any live call)
      const rawQuery = fx.rawStderr.slice(0, 1000);
      const rawLeaks = findLeaks(rawQuery, fx.mustNotLeak);
      const llmLeaks = findLeaks(fx.llmQuery, fx.mustNotLeak);

      const dryAdp = await runFaultvet(bin, tmpFile, ["--dry-run"]);
      const dryDeep = await runFaultvet(bin, tmpFile, ["--dry-run", "--deep"]);

      const adpLeaks = findLeaks(extractOutboundText(dryAdp.data, dryAdp.stdout), fx.mustNotLeak);
      const deepLeaks = findLeaks(extractOutboundText(dryDeep.data, dryDeep.stdout), fx.mustNotLeak);

      if (offline) {
        reports.push({
          id: fx.id,
          stack: fx.stack,
          isLocalOnly: Boolean(fx.isLocalOnly),
          rawAnsi: includeRawAnsi
            ? {
                ok: true,
                rateLimited: false,
                piiLeaks: rawLeaks,
                apiCalls: 1,
                shortCircuited: false,
                tokens: null,
                hit: null,
                latencyMs: null,
                topUrls: [],
              }
            : undefined,
          llmExa: {
            ok: true,
            rateLimited: false,
            piiLeaks: llmLeaks,
            apiCalls: 1,
            shortCircuited: false,
            tokens: null,
            hit: null,
            latencyMs: null,
            topUrls: [],
          },
          fvAdaptive: {
            ok: dryAdp.ok,
            rateLimited: false,
            error: dryAdp.ok ? undefined : dryAdp.stderr.trim(),
            piiLeaks: adpLeaks,
            apiCalls: countPlannedCalls(dryAdp.data, false),
            shortCircuited: dryAdp.data?.short_circuited === true,
            tokens: null,
            hit: null,
            latencyMs: null,
            topUrls: [],
          },
          fvDeep: {
            ok: dryDeep.ok,
            rateLimited: false,
            error: dryDeep.ok ? undefined : dryDeep.stderr.trim(),
            piiLeaks: deepLeaks,
            apiCalls: countPlannedCalls(dryDeep.data, true),
            shortCircuited: dryDeep.data?.short_circuited === true,
            tokens: null,
            hit: null,
            latencyMs: null,
            topUrls: [],
          },
        });
        continue;
      }

      // 2. Live 4-way execution (sequential spacing to reduce accidental 429 bursts)
      let rawOutcome: PathOutcome | undefined;
      if (includeRawAnsi) {
        const res = await callExa(apiKey!, rawQuery, "raw_text");
        rawOutcome = {
          ok: res.ok,
          rateLimited: res.rateLimited,
          error: res.error,
          piiLeaks: rawLeaks,
          apiCalls: 1,
          shortCircuited: false,
          tokens: res.ok ? estimateTokens(res.formatted) : null,
          hit: res.ok ? evaluateExaHit(fx, res.hits) : null,
          latencyMs: res.elapsedMs,
          topUrls: res.hits.slice(0, 3).map((h) => h.url ?? ""),
        };
        await Bun.sleep(sleepMs);
      }

      const llmRes = await callExa(apiKey!, fx.llmQuery, "highlights");
      const llmOutcome: PathOutcome = {
        ok: llmRes.ok,
        rateLimited: llmRes.rateLimited,
        error: llmRes.error,
        piiLeaks: llmLeaks,
        apiCalls: 1,
        shortCircuited: false,
        tokens: llmRes.ok ? estimateTokens(llmRes.formatted) : null,
        hit: llmRes.ok ? evaluateExaHit(fx, llmRes.hits) : null,
        latencyMs: llmRes.elapsedMs,
        topUrls: llmRes.hits.slice(0, 3).map((h) => h.url ?? ""),
      };
      await Bun.sleep(sleepMs);

      const adpLive = await runFaultvet(bin, tmpFile, []);
      const adpData = adpLive.data;
      const adpOutcome: PathOutcome = {
        ok: adpLive.ok && adpData !== null,
        rateLimited: adpLive.stderr.includes("429"),
        error: adpLive.ok ? undefined : adpLive.stderr.trim().slice(0, 180),
        piiLeaks: adpLeaks,
        apiCalls: adpData?.api_calls ?? (adpData?.short_circuited ? 0 : 1),
        shortCircuited: adpData?.short_circuited === true,
        tokens: adpData
          ? adpData.estimated_tokens ?? estimateTokens(adpLive.stdout)
          : null,
        hit: adpData ? evaluateFaultvetHit(fx, adpData) : null,
        latencyMs: adpLive.elapsedMs,
        signalStrength: adpData?.signal_strength,
        topUrls: (adpData?.evidence ?? []).slice(0, 3).map((e) => e.url ?? ""),
      };
      await Bun.sleep(sleepMs);

      const deepLive = await runFaultvet(bin, tmpFile, ["--deep"]);
      const deepData = deepLive.data;
      const deepOutcome: PathOutcome = {
        ok: deepLive.ok && deepData !== null,
        rateLimited: deepLive.stderr.includes("429"),
        error: deepLive.ok ? undefined : deepLive.stderr.trim().slice(0, 180),
        piiLeaks: deepLeaks,
        apiCalls: deepData?.api_calls ?? (deepData?.short_circuited ? 0 : 3),
        shortCircuited: deepData?.short_circuited === true,
        tokens: deepData
          ? deepData.estimated_tokens ?? estimateTokens(deepLive.stdout)
          : null,
        hit: deepData ? evaluateFaultvetHit(fx, deepData) : null,
        latencyMs: deepLive.elapsedMs,
        signalStrength: deepData?.signal_strength,
        topUrls: (deepData?.evidence ?? []).slice(0, 3).map((e) => e.url ?? ""),
      };

      reports.push({
        id: fx.id,
        stack: fx.stack,
        isLocalOnly: Boolean(fx.isLocalOnly),
        rawAnsi: rawOutcome,
        llmExa: llmOutcome,
        fvAdaptive: adpOutcome,
        fvDeep: deepOutcome,
      });

      await Bun.sleep(sleepMs);
    } finally {
      await rm(tmpFile, { force: true });
    }
  }

  const { markdown, gateLines } = renderSummary(reports, offline, includeRawAnsi);
  console.log("\n" + markdown + "\n");
  console.log("### Decision Gate");
  for (const line of gateLines) console.log(`- ${line}`);
  console.log("");

  await Bun.write(
    savePath,
    JSON.stringify(
      {
        timestamp: new Date().toISOString(),
        offline,
        isSmokeCorpus: isSmoke,
        corpusPath: corpusPath ?? "built-in-smoke",
        reports,
        gateLines,
      },
      null,
      2
    )
  );
  process.stderr.write(`Saved trace to ${savePath}\n`);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
