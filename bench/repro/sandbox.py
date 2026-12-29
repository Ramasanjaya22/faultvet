"""Fetch pinned packages per case; run a script offline in both versions."""
import json,subprocess,sys,tempfile,time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
CASES=json.loads((Path(__file__).parent/"cases.json").read_text())
DEPS=Path.home()/".cache/faultvet-repro-test"
def deps(c,s): return DEPS/c/s
def build(c,s):
    """Download on the host without executing package code (wheels only / no npm scripts)."""
    base,pk=CASES[c][s]; d=deps(c,s); d.mkdir(parents=True,exist_ok=True)
    if (d/".ok").exists(): return c,s,0,""
    if CASES[c]["lang"]=="py":
        cmd=["uv","pip","install","-q","--no-config","--only-binary",":all:","--python-platform","x86_64-manylinux_2_28","--python-version",base.split(":")[1].split("-")[0],"--target",str(d),*pk.split()]
    else:
        (d/"package.json").write_text('{"name":"lab","private":true}')
        cmd=["npm","install","--no-audit","--no-fund","--ignore-scripts","--legacy-peer-deps",*pk.split()]
    r=subprocess.run(cmd,cwd=d,text=True,capture_output=True,timeout=300)
    if r.returncode==0: (d/".ok").touch()
    return c,s,r.returncode,r.stderr[-700:]
def run(c,s,code,home=None):
    # home: mount as a private project, so captured logs carry private paths
    js=CASES[c]["lang"]=="js"
    with tempfile.TemporaryDirectory() as d:
        Path(d).chmod(0o755); f=Path(d)/"r"; f.write_text(code); f.chmod(0o644)
        root=home or "/deps"; sp=root+("/.venv/lib/python3.11/site-packages" if home and not js else ""); base=root if js or home else "/work"; dst=base+"/"+("app" if home else "repro")+("." + ("js" if js else "py"))
        if js: (deps(c,s)/dst.split("/")[-1]).touch()
        cmd=["docker","run","--rm","--network","none","--memory","768m","--pids-limit","128","--cap-drop","ALL","--security-opt","no-new-privileges","--user","65534","--tmpfs","/tmp","-e","HOME=/tmp","-e",f"PYTHONPATH={sp}","-e","PYTHONDONTWRITEBYTECODE=1","-e",f"NODE_PATH={root}/node_modules","-v",f"{deps(c,s)}:{sp}:ro","-v",f"{f}:{dst}:ro",*(["-w",root] if js else []),CASES[c][s][0],"timeout","40","node" if js else "python",dst]
        r=subprocess.run(cmd,text=True,capture_output=True,timeout=90)
    return r.returncode,r.stdout+r.stderr
def matches(c,out): return CASES[c]["match"] in out and all(m in out for m in CASES[c].get("must",[]))
def judge(c,code):
    b,f=run(c,"broken",code),run(c,"fixed",code)
    # healthy = clean exit without the target error
    return {"same_error":matches(c,b[1]),"fixed_ok":f[0]==0 and CASES[c]["match"] not in f[1],"broken_tail":b[1][-300:],"fixed_tail":f[1][-300:],"exits":[b[0],f[0]]}
if __name__=="__main__":
    t=time.time(); bad=set()
    with ThreadPoolExecutor(4) as ex:
        for c,s,rc,err in ex.map(lambda a:build(*a),[(c,s) for c in CASES for s in("broken","fixed")]):
            if rc: bad.add(c); print("BUILD FAIL",c,s,err)
    print("build s",round(time.time()-t)); out={}
    for c in CASES:
        if c in bad: continue
        r=out[c]=judge(c,CASES[c]["oracle"]); ok=r["same_error"] and r["fixed_ok"]
        print("OK  " if ok else "FAIL",c,r["exits"],CASES[c].get("note",""))
        if not ok: print("  B:",r["broken_tail"],"\n  F:",r["fixed_tail"])
    Path(__file__).with_name("oracle-results.json").write_text(json.dumps(out,indent=1))
