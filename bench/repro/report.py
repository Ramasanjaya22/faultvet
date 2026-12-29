"""Rerun infra failures once, then write BENCHMARK.md from the saved results."""
import json,glob,sys
import experiment as E
E.use("easy"); easy=list(E.CASES); E.use("all")
IDS={"claude-haiku-5-5":"claude/claude-haiku-5-5","glm-5.3-flash":"workbuddy-ai/glm-5.3-flash","swe-2-flash":"devin/swe-2-flash"}
R={}
for f in sorted(glob.glob("results-all-*.json")):
    m=next((k for k in IDS if k in f),None)
    if not m: continue
    d=json.load(open(f))
    if "--retry" in sys.argv:
        for i,r in enumerate(d):
            if r.get("infra"):
                E.MODEL=IDS[m]
                try: d[i]={**E.trial(r["case"],r["mode"],lambda c,x:E.ask_magpie(E.MODEL,x)),"rerun_after":r["error"]}
                except Exception as e: print("still failing",m,r["case"],repr(e)[:150])
        open(f,"w").write(json.dumps(d,indent=1))
    for r in d: R.setdefault((m,r["mode"]),{})[r["case"]]=r
L=["| Model | Input | Easy (12) | Hard (11) | Total | First try | Avg tokens | Secret sent | Secret in script |","|---|---|---|---|---|---|---|---|---|"]
for (m,mode),d in R.items():
    v=list(d.values()); ok=lambda S:sum(d[c]["ok"] for c in S)
    hard=[c for c in d if c not in easy]
    L.append(f"| {m} | {mode} | {ok(easy)} | {ok(hard)} | **{ok(d)}/{len(d)}** | {sum(r['ok'] and r['tries']==1 for r in v)} | {sum(r.get('tokens',0) for r in v)//len(v)} | {sum(bool(r.get('leaked_sent')) for r in v)} | {sum(bool(r.get('leaked_script')) for r in v)} |")
K=list(R); T=["| Case | "+" | ".join(f"{m.split('-')[0]} {x}" for m,x in K)+" |","|---"*(len(K)+1)+"|"]
for c in E.CASES:
    T.append(f"| {c} | "+" | ".join((str(R[k][c]["tries"]) if R[k][c]["ok"] else "infra" if R[k][c].get("infra") else "FAIL*" if R[k][c]["same_error"] else "FAIL") for k in K)+" |")
body="\n".join(L)+"\n\nNumber = attempts needed. FAIL* = same error in the broken version, but the script did not run cleanly in the healthy version.\n\n"+"\n".join(T)
print(body)
open("BENCHMARK.md","w").write("""# faultvet repro benchmark (2026-12-29)

Task: turn an error log into a small script that raises the same error in the broken version and runs cleanly in the fixed one.
12 upstream cases + 11 harder cases from fake apps that really crashed. Offline containers, max 5 attempts. The model is offered no tools
and is never told the fixed version. Asked through the local Magpie gateway. One run per cell. Nemotron was not tested.

Inputs: allow = error lines, library frames, versions. scrub = current faultvet scrubber. raw = full log with planted fake secrets.

"""+body+"""

## Run it

Needs Python 3, Docker, uv and npm. Run from this folder:

```sh
python3 sandbox.py      # fetch the pinned packages, check the 12 upstream cases
python3 make_hard.py    # rebuild and check the 11 harder cases
python3 experiment.py --mock --set all --modes allow,scrub,raw   # fake answers, no model
python3 experiment.py --model <magpie model id> --set all        # real run
python3 report.py       # rebuild this file from the saved results
```

Scripts run in containers with no network. All secrets in the logs are fake.
The `results-all-*.json` files hold every script and its output.

## Known limits
- One run per cell: differences of 1-2 cases are not evidence.
- 23 cases, all public libraries; the 12 easy ones are famous errors the models may have memorised.
- urllib3 is simulated. The openai scrub/null-text pass bypassed openai/__init__.py but still ran the library's own code.
- Disputed strict failures: path-to-regexp `parse(':')`, gulp `graceful-fs/fs.js` (the healthy version has a different API or no such file),
  bcrypt loop (timeout) and express status without ending the response (hang). Not re-scored.
- Correctly rejected: css-loader called with a fake context, bcrypt with an invalid salt, an http request without express.
- Easy pass checks match text only; hard cases (except numpy) also require the right library frame.
""")
