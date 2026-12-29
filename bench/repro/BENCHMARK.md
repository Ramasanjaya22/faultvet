# faultvet repro benchmark (2026-12-29)

Task: turn an error log into a small script that raises the same error in the broken version and runs cleanly in the fixed one.
12 upstream cases + 11 harder cases from fake apps that really crashed. Offline containers, max 5 attempts. The model is offered no tools
and is never told the fixed version. Asked through the local Magpie gateway. One run per cell. Nemotron was not tested.

Inputs: allow = error lines, library frames, versions. scrub = current faultvet scrubber. raw = full log with planted fake secrets.

| Model | Input | Easy (12) | Hard (11) | Total | First try | Avg tokens | Secret sent | Secret in script |
|---|---|---|---|---|---|---|---|---|
| claude-haiku-5-5 | allow | 10 | 10 | **20/23** | 17 | 7140 | 0 | 0 |
| claude-haiku-5-5 | scrub | 11 | 9 | **20/23** | 16 | 6985 | 1 | 0 |
| claude-haiku-5-5 | raw | 11 | 8 | **19/23** | 18 | 6803 | 23 | 1 |
| glm-5.3-flash | allow | 12 | 8 | **20/23** | 16 | 2613 | 0 | 0 |
| swe-2-flash | allow | 10 | 9 | **19/23** | 15 | 4476 | 0 | 0 |

Number = attempts needed. FAIL* = same error in the broken version, but the script did not run cleanly in the healthy version.

| Case | claude allow | claude scrub | claude raw | glm allow | swe allow |
|---|---|---|---|---|---|
| hf-cached-download | 1 | 1 | 1 | 1 | 2 |
| openai-proxies | 1 | 1 | 1 | 1 | 1 |
| markupsafe-soft-unicode | 1 | 1 | 1 | 1 | 1 |
| jinja-escape | 1 | 1 | 1 | 1 | 1 |
| urllib3-libressl | 1 | 1 | 1 | 1 | 1 |
| bcrypt-about | 1 | 1 | 1 | 1 | 1 |
| numpy-float | 1 | 1 | 1 | 1 | 1 |
| webpack-ossl | 2 | 1 | 2 | 3 | FAIL |
| express-path-to-regexp | FAIL* | FAIL* | FAIL* | 1 | FAIL |
| react-hooks-eslint9 | 5 | 1 | 1 | 1 | 4 |
| gulp-primordials | FAIL* | 2 | 1 | 1 | 1 |
| npm-optional-deps | 1 | 1 | 1 | 1 | 1 |
| openai-null-text | 1 | 4 | 1 | 2 | 1 |
| openai-null-content | 3 | 2 | FAIL | FAIL | FAIL* |
| bcrypt-wrap-probe | 1 | 1 | 1 | 1 | 1 |
| bcrypt-nul-digest | 1 | FAIL* | 1 | 1 | FAIL* |
| numpy-copy-false | 1 | 1 | 1 | 3 | 1 |
| numpy-uint8-bounds | 1 | 1 | 1 | 1 | 1 |
| numpy-ragged-3d | 1 | 1 | 1 | 1 | 1 |
| webpack-loader-options | FAIL* | FAIL* | FAIL* | 2 | 2 |
| webpack-terser-hooks | 1 | 1 | 1 | infra | 1 |
| express-query-getter | 1 | 1 | FAIL* | 1 | 1 |
| express-status-type | 1 | 2 | 1 | FAIL* | 3 |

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
