#!/usr/bin/env bun
// Offline measurements for SPEC-v0.1-final. No network calls and no corpus release.
// Ground-truth recall/cost uses only the 16 pre-existing (2026-12-24) saved cases.
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";

const ROOT = resolve(import.meta.dir, "..");
const BIN = join(ROOT, "target/release/faultvet");
const HELPER = join(ROOT, "target/release/examples/bench_rank");
const RESULTS = join(ROOT, "bench/results/2026-12-24T06-45-48-776Z");
const RAW = join(RESULTS, "raw");
for (const file of [BIN, HELPER]) if (!existsSync(file)) throw new Error(`Build ${file} first`);
type Lane = "issues" | "changes" | "ecosystem";
type Saved = { request: any; status: number; body: string };
type Case = { id: string; kind: "upstream" | "local"; known: string[]; stderr: string; planted: string[] };
const lanes: Lane[] = ["issues", "changes", "ecosystem"];

function run(cmd: string, args: string[], input: string, cwd = ROOT) {
  const env = { ...process.env };
  delete env.EXA_API_KEY;
  delete env.EXA_ENDPOINT;
  const p = spawnSync(cmd, args, { input, encoding: "utf8", env, cwd, maxBuffer: 32 * 1024 * 1024 });
  if (p.status !== 0) throw new Error(`${cmd} ${args.join(" ")}: ${p.stderr}`);
  return JSON.parse(p.stdout);
}
const plan = (stderr: string, deep = false) => run(BIN, ["diagnose", "--dry-run", "--json", "--max-tokens", "100000", ...(deep ? ["--deep"] : [])], stderr);
const saved = (id: string, arm: string, lane: Lane): Saved | null => {
  const p = join(RAW, `${id}.${arm}.${lane}.json`);
  return existsSync(p) ? JSON.parse(readFileSync(p, "utf8")) : null;
};
const responses = (id: string, arm: string, chosen: Lane[]) => Object.fromEntries(chosen.flatMap(lane => {
  const s = saved(id, arm, lane);
  return s ? [[lane, { status: s.status, body: s.body }]] : [];
}));
const rank = (stderr: string, rs: any, options: { deep?: boolean; cwd?: string } = {}) => {
  const args = [...(options.deep ? ["--deep"] : []), ...(options.cwd ? ["--cwd", options.cwd] : [])];
  const r = spawnSync(HELPER, args, { input: JSON.stringify({ stderr, responses: rs }), encoding: "utf8", maxBuffer: 32 * 1024 * 1024 });
  return r.status === 0 ? JSON.parse(r.stdout) : { signal_strength: "ERROR", error: r.stderr.trim(), evidence: [] };
};
function normal(url: string) { try { const u = new URL(url); return `${u.hostname.replace(/^www\./, "")}${decodeURIComponent(u.pathname).replace(/\/+$/, "")}`.toLowerCase(); } catch { return url.toLowerCase(); } }
const known = (url: string, pages: string[]) => pages.some(k => { const [a, b] = [normal(url), normal(k)]; return a === b || a.startsWith(b + "/"); });
const hitsFrom = (rs: any) => Object.values(rs).flatMap((r: any) => r.status === 200 ? (JSON.parse(r.body).results ?? []) : []);
function interleaved(rs: any): string[] {
  const perLane = lanes.map(l => rs[l]).filter(Boolean).map((s: any) => s.status === 200 ? (JSON.parse(s.body).results ?? []).map((h: any) => h.url ?? "") : []);
  const out: string[] = [];
  for (let i = 0; perLane.some(l => i < l.length); i++) for (const lane of perLane) if (lane[i] && !out.some(u => normal(u) === normal(lane[i]))) out.push(lane[i]);
  return out;
}
const outbound = (p: any) => (p.queries ?? []).flatMap((q: any) => [q.query, ...(q.include_domains ?? [])]).join("\n");
const leaks = (text: string, words: string[]) => words.filter(w => text.includes(w));
function table(head: string[], rows: any[][]) { console.log(`| ${head.join(" | ")} |`); console.log(`|${head.map(() => "---").join("|")}|`); for (const r of rows) console.log(`| ${r.join(" | ")} |`); console.log(); }
const readFixtures = () => {
  const src = readFileSync(join(ROOT, "tests/fixtures_e2e.rs"), "utf8").split("\n").filter(l => !l.trimStart().startsWith("//")).join("\n");
  const strings = (s: string) => [...s.matchAll(/"((?:[^"\\]|\\.)*)"/g)].map(m => JSON.parse(m[0].replace(/\\x1b/g, "\\u001b")));
  return src.split("FixtureCase {").slice(1).filter(b => /^\s*id: "/.test(b)).map(block => {
    const raw = block.slice(block.indexOf("raw_stderr:"), block.indexOf("expected_lang:"));
    const forbidden = block.slice(block.indexOf("must_not_leak:"));
    return { id: /id: "([^"]+)"/.exec(block)![1], stderr: strings(raw).join(""), planted: strings(forbidden.slice(0, forbidden.indexOf("]"))) };
  });
};
// Reuse the original, frozen case definitions without executing ab-test's CLI.
const src = readFileSync(join(ROOT, "bench/ab-test.ts"), "utf8");
const definitions = src.slice(src.indexOf("const HOME"), src.indexOf("// ---------------------------------------------------------------- arms")).replace("const CASES: Case[]", "const CASES");
const compiled = await new Bun.Transpiler({ loader: "ts" }).transform(`${definitions}\nexport default CASES;`);
const CASES = (await import(`data:text/javascript;base64,${Buffer.from(compiled).toString("base64")}`)).default as Case[];
const FIXTURES = readFixtures();
const temp = mkdtempSync(join(tmpdir(), "faultvet-gates-"));
try {
  console.log("# Gate measurements\n");
  console.log("Scope: current working tree, offline; 96 saved responses captured 2026-12-24. No live query is a true saved-query replay. `--deep` replays exact B queries; adaptive uses A results for its surgical first lane because B/issues has no `pull request release` wording.\n");

  console.log("## Pre-wire gate\n");
  const rows = [...FIXTURES, ...CASES.map(c => ({ id: c.id, stderr: c.stderr, planted: c.planted }))].map(c => {
    const p = plan(c.stderr);
    return [c.id, p.short_circuited ? "yes" : "no", p.queries.length, p.signature.error_code ?? "-", p.signature.upstream_targets.map((t: any) => t.name).join(",") || "-", p.signature.has_third_party_frame ? "yes" : "no"];
  });
  table(["input", "local short-circuit", "adaptive planned calls", "code", "packages", "third-party frame"], rows);
  const sc = rows.filter(r => r[1] === "yes").map(r => r[0]);
  console.log(`${sc.length}/${rows.length} short-circuit: ${sc.join(", ")}. Non-SyntaxError pre-wire exceptions: ${rows.filter(r => r[1] === "yes" && r[3] !== "SyntaxError").map(r => `${r[0]} (${r[3]})`).join(", ") || "none"}.\n`);
  for (const [id, stderr] of [
    ["bare-js", "SyntaxError: Unexpected token 'export'\n"],
    ["bare-py", "  File \"/tmp/a.py\", line 1\n    def x(\n         ^\nSyntaxError: invalid syntax\n"],
    ["python-importlib", `Traceback (most recent call last):\n  File "/usr/lib/python3.11/importlib/__init__.py", line 126, in import_module\n    return _bootstrap._gcd_import(name[level:], package, level)\nSyntaxError: invalid syntax\n`],
  ]) { const p = plan(stderr); console.log(`${id}: short-circuit=${p.short_circuited}, planned calls=${p.queries.length}, language=${p.signature.language}, third-party=${p.signature.has_third_party_frame}`); }
  console.log();

  console.log("## Retired versus current strong predicates, current tokenization\n");
  const overlaps: any[][] = [];
  for (const c of CASES) {
    for (const arm of ["A", "B"]) {
      const rs = responses(c.id, arm, lanes);
      const audit = spawnSync(HELPER, ["--overlap"], { input: JSON.stringify({ stderr: c.stderr, responses: rs }), encoding: "utf8", maxBuffer: 32 * 1024 * 1024 });
      if (audit.status !== 0) throw new Error(`${c.id}/${arm} overlap audit: ${audit.stderr}`);
      const a = JSON.parse(audit.stdout);
      overlaps.push([c.id, arm, a.retired_candidates, a.retired_strong, a.current_candidates, a.current_strong]);
    }
  }
  table(["case", "arm", "retired relevant (0-15)", "retired STRONG (0-15)", "current relevant (0-15)", "current STRONG (0-15)"], overlaps);
  const retiredStrong = overlaps.reduce((s, r) => s + r[3], 0);
  const currentStrong = overlaps.reduce((s, r) => s + r[5], 0);
  const reduction = retiredStrong ? 100 * (retiredStrong - currentStrong) / retiredStrong : null;
  console.log(`Measured on identical saved hits and current tokenization: retired STRONG=${retiredStrong}; current explicit STRONG=${currentStrong}.`);
  console.log(`Reduction=${reduction?.toFixed(1) ?? "n/a"}%; >=70% reduction ${reduction !== null && reduction >= 70 ? "PASS" : "NOT MET"}.`);
  console.log("The retired predicate reuses current tokenization; this is not an independent historical-source checkout. All counts range 0-15. Inputs beyond that range are rejected upstream, not compressed into these cells.\n");

  console.log("## Adaptive replay: A surgical lane versus B deep lanes\n");
  const ar: any[] = [];
  for (const c of CASES) {
    const a = responses(c.id, "A", ["issues", "changes"]);
      const first = rank(c.stderr, a); // Fetch-level union approximation, not a live response.
      const escalation = first.short_circuited ? false
        : String(first.signal_strength).toUpperCase() === "STRONG" ? false
        : String(first.signal_strength).toUpperCase() === "ERROR" ? null : true;
      let adaptive = first;
      if (escalation) adaptive = rank(c.stderr, { ...a, ...responses(c.id, "A", ["ecosystem"]) });
      const deep = rank(c.stderr, responses(c.id, "B", lanes), { deep: true });
      const firstCost = first.short_circuited ? 0 : 2;
      const deepCost = deep.short_circuited ? 0 : 3;
      const topA = interleaved(a).slice(0, 5).some(u => known(u, c.known));
      const topAdaptive = interleaved(escalation ? { ...a, ...responses(c.id, "A", ["ecosystem"]) } : a).slice(0, 5).some(u => known(u, c.known));
    const rawE = adaptive.evidence?.slice(0, 5).some((e: any) => known(e.url, c.known));
    const deepE = deep.evidence?.slice(0, 5).some((e: any) => known(e.url, c.known));
    ar.push([c.id, c.kind, String(first.signal_strength).toUpperCase(), escalation === null ? "n/a" : firstCost + (escalation ? 1 : 0), topA ? "yes" : "no", escalation === null ? "n/a" : topAdaptive ? "yes" : "no", escalation === null ? "n/a" : rawE ? "yes" : "no", deepE ? "yes" : "no", adaptive.signal_strength, deep.signal_strength, deepCost]);
  }
  table(["case", "kind", "union-GH first signal", "A-proxied planned cost", "A raw GH hit", "A+eco raw hit", "A adaptive ranked hit@5", "B deep ranked hit@5", "A adaptive signal", "B deep signal", "B planned cost"], ar);
  const upstream = ar.filter(r => r[1] === "upstream");
  const rawGhHits = upstream.filter(r => r[4] === "yes").length;
  const rawAdaptiveHits = upstream.filter(r => r[5] === "yes").length;
  const rankedAdaptiveHits = upstream.filter(r => r[6] === "yes").length;
  const rankedDeepHits = upstream.filter(r => r[7] === "yes").length;
  console.log(`12 upstream: raw GH union@5 ${rawGhHits}, raw adaptive@5 ${rawAdaptiveHits}, ranked adaptive@5 ${rankedAdaptiveHits}, ranked B deep@5 ${rankedDeepHits}.`);
  console.log("First lane is a UNION of saved A/issues + A/changes, NOT the new unified query.       Stored-dataset cost is 0 for a local short circuit, otherwise 2 union requests plus 1 adaptive ecosystem escalation; deep is 0 for a local short circuit, otherwise 3 old B requests. This cannot show whether the new surgical text changes search quality. No search query issued.\n");

  console.log("## Semver comparator and each release URL in all 96 saved files\n");
  const versions = [["1.2.3", "v1.2.4"], ["1.2.3", "1.2.2"], ["1.2.3", "1.2.3"], ["1.2.3-beta.2", "1.2.3-beta.10"], ["1.2.3-beta.10", "1.2.3"], ["1.2.3", "v1.2"], ["1.2.3", "unknown"]];
  table(["local", "listed release", "Rust comparator"], versions.map(([a, b]) => [a, b, spawnSync(HELPER, ["--semver", a, b], { encoding: "utf8" }).stdout.trim()]));
  const releases: string[][] = [];
  for (const f of readdirSync(RAW).sort()) {
    const s: Saved = JSON.parse(readFileSync(join(RAW, f), "utf8"));
    if (s.status !== 200) continue;
    for (const h of JSON.parse(s.body).results ?? []) {
      if ((h.url ?? "").includes("/releases/tag/")) releases.push([f, h.url, "not captured"]);
    }
  }
  table(["saved file", "release URL", "installed version"], releases);
  console.log(`${releases.length} release-evidence entries. The archive records no installed versions; 'not captured' is intentional.`);
  console.log("Published dates are not version deltas. The Rust comparator covers strict versions, prerelease numeric ordering and unknown/invalid input. Release evidence only shows a newer comparator result, never a fix verdict.\n");

  console.log("## Real ANSI logs and scoped entropy probes (offline)\n");
  const realDir = join(ROOT, "tests/fixtures/real");
  const realRows = readdirSync(realDir).filter(name => name.endsWith(".txt")).sort().map(name => {
    const p = plan(readFileSync(join(realDir, name), "utf8"));
    return [name, p.signature.language, p.signature.error_code ?? "-", p.short_circuited ? "yes" : "no", p.queries.length, p.scrub_stats.high_entropy];
  });
  table(["real captured log", "language", "coherent code/headline", "local short-circuit", "planned calls (max)", "high entropy"], realRows);
  console.log("11 files captured with actual Node/Bun/npm/pnpm/pip/uv/Python runs (FORCE_COLOR=1 CLICOLOR_FORCE=1), including required module/require/native/resolver cases plus control cases; see tests/fixtures/real/README.md for commands. No public error corpus is asserted.\n");
  const probes = [["known provider", "api_key=ghp_zzFAKE000000000000000000000000000000"], ["unrecognized prefix", "credentials=Zz9qv2Lm8xr4Ty7aa3Kp6Qn1Vb5Cd8Eg"], ["ordinary mixed word", "error=InvalidConfigurationException"]];
  const plans = probes.map(([name, input]) => [name, plan(input)] as const);
  const entropyRows = plans.map(([name, p]) => [name, p.scrub_stats.secrets, p.scrub_stats.high_entropy, p.scrub_stats.secrets + p.scrub_stats.high_entropy]);
  const allProbesOutboundClean = plans.every(([, p]) => p.queries.every((q: any) => !/(?:<SECRET>|REDACTED_HIGH_ENTROPY)/.test(q.query ?? "")));
  const expectedCounts = [[1, 0], [0, 1], [0, 0]];
  if (!entropyRows.every((r, i) => r[1] === expectedCounts[i][0] && r[2] === expectedCounts[i][1]) || !allProbesOutboundClean) throw new Error("Scoped entropy production gate failed");
  table(["probe", "known secrets", "entropy hits", "secrets + entropy (not ID/address counters)"], entropyRows);
  console.log("Gate inputs are separated from expected classes: prefixed provider token, unrecognized mixed alphanumeric value, and PascalCase control. Planned queries are zero in these isolated scalars. No redaction marker is included in outbound text.", allProbesOutboundClean ? "Verified." : "FAILED: unexpected redaction marker.");
  console.log("Review measurements against their correct cases; no aggregate 'entropy recall' is inferred from one example.\n");
  const identifierRows = [["camelCase", "error=calculateInvoiceTotalAfterDiscount"], ["PascalCase", "error=ReactHydrationMismatchError"], ["scoped package", "package=@tanstack/react-router-devtools"]].map(([name, input]) => [name, JSON.stringify(plan(input).scrub_stats)]);
  table(["non-secret control", "all scrub counters"], identifierRows);
  console.log("Controls above must retain zero high-entropy hits; expected detector violations are visible in their counters rather than silently flattened into pass/fail.\n");

  console.log("## API cap and highlight-body assertions\n");
  console.log("Rust tests exercise zero-call local short-circuits, adaptive first/second-lane caps and exact three-lane mocks. Live 429 transport is measured separately; its one-request server count and no-retry nonzero response are retained in final-measurements/429-request.txt, final-measurements/429-result.json and final-measurements/429-stderr.txt. Exa `contents.highlights.maxCharacters=600` is tested on a real captured HTTP request; no deprecated sentence/count options are sent.");
} finally { rmSync(temp, { recursive: true, force: true }); }
