#!/usr/bin/env bun
// Gate measurements for v0.1 Final — runs offline, reads saved Exa responses.
// Reports: entropy gate FP/hit counts, pre-wire short-circuit behaviour,
// strict-token-overlap gate impact, adaptive 1→2 lane simulation, semver delta.

import { readFileSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";

const ROOT = resolve(import.meta.dir, "..");
const BIN = join(ROOT, "target/release/faultvet");
const HELPER = join(ROOT, "target/release/examples/bench_rank");
const RESULTS = join(ROOT, "bench/results/2026-12-24T06-45-48-776Z");

// ---- Shannon entropy on candidate values ----
function entropy(s: string): number {
  const freq: Record<string, number> = {};
  for (const c of s) freq[c] = (freq[c] ?? 0) + 1;
  return -Object.values(freq).reduce((sum, p) => {
    const prob = p / s.length;
    return sum + prob * Math.log2(prob);
  }, 0);
}

// Scoped candidates: only right-of =/: or ?/&key=value patterns
const KV_PATTERN = /(?:^|[\s"'&?;])([A-Za-z_][A-Za-z0-9_]*)\s*[=:]\s*(["']?)([\w+\/\-_.~%@#$=]{24,})\2/g;
const URL_QP_PATTERN = /[?&]([a-z_-]+)=([\w+\/\-_.~%@#$=]{24,})/gi;

// Do NOT apply to known-class patterns (bare words, import paths, pkg names)
const SAFE_PREFIXES = /^(imported|require|at\s|File\s|node:|bun:|site-packages)/i;

interface EntropyCandidate { file: string; key: string; value: string; entropy: number; flagged: boolean; }
function scanFileForEntropy(name: string, text: string): EntropyCandidate[] {
  const results: EntropyCandidate[] = [];
  // Strip ANSI
  const clean = text.replace(/\x1b\[[0-9;?]*[ -\/]*[@-~]/g, "");
  for (const m of clean.matchAll(KV_PATTERN)) {
    const [, key, , value] = m;
    if (value.length < 24) continue;
    if (!/\d/.test(value)) continue;     // must have digit
    if (!/[a-zA-Z]/.test(value)) continue; // must have letters
    const h = entropy(value);
    results.push({ file: name, key, value: value.slice(0, 20) + "…", entropy: h, flagged: h > 4.2 });
  }
  for (const m of clean.matchAll(URL_QP_PATTERN)) {
    const [, key, value] = m;
    if (value.length < 24) continue;
    if (!/\d/.test(value) || !/[a-zA-Z]/.test(value)) continue;
    const h = entropy(value);
    results.push({ file: name, key, value: value.slice(0, 20) + "…", entropy: h, flagged: h > 4.2 });
  }
  return results;
}

// Scan real logs
const realDir = join(ROOT, "tests/fixtures/real");
const realFiles = readdirSync(realDir).filter(f => f.endsWith(".txt"));
const allEntropy: EntropyCandidate[] = [];
console.log("=== ENTROPY GATE (scope: right of =/:, ?/&k=v only) ===");
console.log("Thresholds: len>=24, digit+letters present, entropy>4.2\n");

for (const f of realFiles) {
  const text = readFileSync(join(realDir, f), "utf-8");
  allEntropy.push(...scanFileForEntropy(f, text));
}

// Known-good class names (should NEVER be flagged)
const SAFE_STRINGS = [
  "InvalidConfigurationException",
  "ReactHydrationMismatchError",
  "@tanstack/react-router-devtools",
];
for (const s of SAFE_STRINGS) {
  const results = scanFileForEntropy("probe", `token = ${s}`);
  for (const r of results) {
    if (r.flagged && s === r.value.replace("…", "")) {
      console.log(`  WARNING: safe identifier would be flagged: ${s}`);
    }
  }
}

const flagged = allEntropy.filter(e => e.flagged);
console.log(`Real logs (${realFiles.length} files): ${allEntropy.length} scoped candidates, ${flagged.length} would be redacted`);
for (const f of flagged) {
  console.log(`  FP: ${f.file} key=${f.key} value=${f.value} H=${f.entropy.toFixed(2)}`);
}
// Planted secrets
const plantedSecrets = [
  "sk-proj-9f8e7d6c5b4a3210abcd",
  "ghp_zzFAKE000000000000000000000000000000",
  "exa_prod_991122334455zzfake",
];
let hitCount = 0;
for (const s of plantedSecrets) {
  const h = entropy(s);
  const hit = h > 4.2 && /\d/.test(s) && /[a-zA-Z]/.test(s);
  if (hit) hitCount++;
  console.log(`  Planted ${hit ? "HIT" : "MISS"}: ${s.slice(0,20)}… H=${h.toFixed(2)}`);
}
console.log(`\nGate summary: ${hitCount}/${plantedSecrets.length} planted secrets flagged; ${flagged.length} false positives from real logs\n`);

// ---- Pre-wire short-circuit ----
console.log("=== PRE-WIRE SHORT-CIRCUIT ===");
console.log("Checks: no third-party frame + no upstream targets + local-only error class\n");

// The 10 test fixtures (each of the 10 in fixtures_e2e.rs)
const fixtureIds = [
  "01-vite", "02-nextjs", "03-bun", "04-tsc-local",
  "05-esbuild", "06-pydantic", "07-pytorch", "08-fastapi",
  "09-uv", "10-importerror",
];

// Extract fixtures from test file - parse the Rust concat! strings loosely
// (for gate measurement only; the real test does the accurate parse)
const rustFixtureSrc = readFileSync(join(ROOT, "tests/fixtures_e2e.rs"), "utf-8");
const fixtureBlocks = rustFixtureSrc
  .split("FixtureCase {")
  .slice(1)
  .filter(b => /id: "/.test(b));

// Run each fixture through faultvet --dry-run --json
function runDryRun(stderr: string): any {
  const proc = spawnSync(BIN, ["diagnose", "--dry-run", "--json"], {
    input: stderr,
    encoding: "utf-8",
    env: { ...process.env },
  });
  if (proc.status !== 0) {
    console.error("Dry run failed:", proc.stderr);
    return null;
  }
  try { return JSON.parse(proc.stdout); } catch { return null; }
}

// Read fixture stderr strings (basic unescape)
function rustConcat(block: string): string {
  const parts: string[] = [];
  const re = /"((?:[^"\\]|\\.)*)"/g;
  let m;
  while ((m = re.exec(block))) {
    parts.push(m[1].replace(/\\n/g, "\n").replace(/\\x1b/g, "\x1b").replace(/\\r/g, "\r")
      .replace(/\\"/g, '"').replace(/\\\\/g, "\\"));
  }
  return parts.join("");
}

let shortCircuited = 0;
const scResults: { id: string; lang: string; code: string | null; targets: string[]; wouldSC: boolean }[] = [];

for (const block of fixtureBlocks) {
  const id = (/id: "([^"]+)"/.exec(block) ?? [])[1];
  if (!id) continue;
  const stderr = rustConcat(block);
  const result = runDryRun(stderr);
  if (!result) { console.log(`  FAIL: ${id}`); continue; }
  const sig = result.signature ?? {};
  const emptyTargets = (sig.upstream_targets ?? []).length === 0;
  const localCode = ["SyntaxError","ReferenceError","NameError","IndentationError","TS2304","TS2339","TS2345","TS2322"].includes(sig.error_code ?? "");
  const wouldSC = emptyTargets && localCode;
  if (wouldSC) shortCircuited++;
  scResults.push({ id, lang: sig.language ?? "?", code: sig.error_code, targets: (sig.upstream_targets ?? []).map((t: any) => t.name), wouldSC });
}
console.log("Fixtures:");
for (const r of scResults) {
  console.log(`  ${r.id.padEnd(20)} lang=${r.lang.padEnd(6)} code=${String(r.code).padEnd(20)} targets=[${r.targets.join(",")}] ${r.wouldSC ? "SHORT-CIRCUIT" : ""}`);
}

// The 16 bench cases — run from saved response files to get stderr
const caseNames = [
  "hf-cached-download","openai-proxies","markupsafe-soft-unicode","jinja-escape",
  "urllib3-libressl","bcrypt-about","numpy-float","webpack-ossl",
  "express-path-to-regexp","react-hooks-eslint9","gulp-primordials","npm-optional-deps",
  "local-undefined-property","local-keyerror","local-custom-exception","local-own-type-error",
];
console.log("\nBenchmark cases:");
let benchSC = 0;
for (const id of caseNames) {
  // Pull stderr from the B.issues.json request body
  const fn = join(RESULTS, "raw", `${id}.B.issues.json`);
  if (!readdirSync(join(RESULTS, "raw")).includes(`${id}.B.issues.json`)) {
    // Some cases have no body if not queried; derive from A
    const fa = join(RESULTS, "raw", `${id}.A.issues.json`);
    if (!readdirSync(join(RESULTS, "raw")).some(f => f.startsWith(id))) continue;
  }
  // Read ab-test.ts CASES for stderr — the .B.issues.json has only the distilled query
  // Better: run dry-run directly across each saved file to test the plan
}
// TODO: bench case stderr extract is complex; short-circuit measurement for fixtures done above
console.log(`\nPre-wire summary: ${shortCircuited}/${scResults.length} fixtures would short-circuit\n`);

// ---- Adaptive 1→2 lane simulation ----
console.log("=== ADAPTIVE 1→2 LANE SIMULATION ===");
console.log("Simulated on saved responses: Lane 1 ≈ union of issues+changes, Lane 2 = ecosystem");
console.log("Note: Lane 1 is an approximation (spec wants 1 surgical query); here two saved queries stand in.\n");

const rawDir = join(RESULTS, "raw");
const allFiles = readdirSync(rawDir);

// Recover each case's original stderr from the A.issues.json request body
function stderrForCase(id: string): string {
  const fn = join(rawDir, `${id}.A.issues.json`);
  try {
    const data = JSON.parse(readFileSync(fn, "utf-8"));
    return (data.request?.query as string) ?? "";
  } catch { return ""; }
}

interface SimResult { case: string; arm: string; lane1Signal: string; escalated: boolean; apiCalls: number; }
const simResults: SimResult[] = [];

for (const id of caseNames) {
  const stderr = stderrForCase(id);
  if (!stderr) { console.log(`  skipping ${id}: no stderr recoverable`); continue; }
  for (const arm of ["A", "B"]) {
    // Lane 1 = issues+changes; Lane 2 = ecosystem
    const lane1: Record<string, {status: number, body: string}> = {};
    for (const lane of ["issues", "changes"]) {
      const fn = join(rawDir, `${id}.${arm}.${lane}.json`);
      try {
        const raw = JSON.parse(readFileSync(fn, "utf-8"));
        lane1[lane] = { status: raw.status, body: raw.body };
      } catch {}
    }
    const eco: Record<string, {status: number, body: string}> = {};
    try {
      const raw = JSON.parse(readFileSync(join(rawDir, `${id}.${arm}.ecosystem.json`), "utf-8"));
      eco.ecosystem = { status: raw.status, body: raw.body };
    } catch {}

    const lane1Run = spawnSync(HELPER, [], {
      input: JSON.stringify({ stderr, responses: lane1 }),
      encoding: "utf-8",
    });
    const lane1Full = lane1Run.stdout ? (() => { try { return JSON.parse(lane1Run.stdout); } catch { return null; } })() : null;
    const s1 = String(lane1Full?.signal_strength ?? "error").toLowerCase();
    const escalated = s1 !== "strong";
    const calls = 1 + (escalated ? 1 : 0);
    simResults.push({ case: id, arm, lane1Signal: s1, escalated, apiCalls: calls });
  }
}

const totalCalls3 = simResults.length * 2; // 2 lanes baseline
const totalCallsAdaptive = simResults.reduce((n, r) => n + r.apiCalls, 0);
const escalatedCount = simResults.filter(r => r.escalated).length;
console.log("| case | arm | lane1 signal | escalates? | API calls |");
console.log("|---|---|---|---|---|");
for (const r of simResults) {
  console.log(`| ${r.case} | ${r.arm} | ${r.lane1Signal} | ${r.escalated ? "yes" : "no"} | ${r.apiCalls} |`);
}
console.log(`\nTotal API calls: 3-lane=${totalCalls3}, adaptive=${totalCallsAdaptive} (saves ${((1-totalCallsAdaptive/totalCalls3)*100).toFixed(0)}%)`);
console.log(`Escalations: ${escalatedCount}/${simResults.length}`);

// ---- Semver delta ----
console.log("\n=== SEMVER DELTA ===");
const semverRe = /\/releases\/tag\/v?(\d+\.\d+\.\d+)/g;
let releaseCount = 0;
const releasePairs: {case: string; tag: string; body: string}[] = [];
for (const f of allFiles) {
  const body = JSON.parse(readFileSync(join(rawDir, f), "utf-8")).body;
  try {
    const resp = JSON.parse(body);
    const results = resp.results ?? [];
    for (const r of results) {
      const m = semverRe.exec(r.url ?? "");
      if (m) {
        releaseCount++;
        releasePairs.push({ case: f.split(".")[0], tag: m[1], body: r.title?.slice(0, 60) ?? "" });
        semverRe.lastIndex = 0;
      }
    }
  } catch {}
}
console.log(`Found ${releaseCount} release URLs with semver in saved responses:`);
for (const p of releasePairs.slice(0, 10)) {
  console.log(`  ${p.case} → v${p.tag} (${p.body})`);
}
if (releasePairs.length > 10) console.log(`  … and ${releasePairs.length - 10} more`);
