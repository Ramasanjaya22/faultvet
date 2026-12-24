# Four-lane saved-response approximation

No network calls. Raw/LLM are respectively saved A/B issue-lane responses, NOT raw-ANSI text/latency replays. Adaptive substitutes A/issues UNION A/changes for its current unified query; this is not a response to the current surgical query. Deep replays B exactly. All adaptive call counts estimate stored-dataset cost; no four-lane live accuracy claim follows.

### Aggregate Comparison

| Path | Saved-Response Known PII Markers in Query Proxy | Estimated Stored-Dataset Calls (Total / Avg) | Estimated Tokens | Hit@3 (Upstream) | Restraint (Local) | Avg Latency (ms) | 429/Err |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Raw-text Exa (saved-response approximation) | 57 | 16 (1.00) | - | 5/12 | 0/4 | - | 0 |
| LLM-Summarized + Exa | 1 | 16 (1.00) | - | 6/12 | 0/4 | - | 0 |
| faultvet Adaptive (1->2) (saved-response approximation) | 1 | 30 (1.88) | 725 | 6/12 | 3/4 | - | 0 |
| faultvet Deep (3-lane) (saved-response approximation) | 1 | 42 (2.63) | 828 | 4/12 | 3/4 | - | 0 |

### Per-Case Breakdown (`calls | leaks | tokens | hit`)

| Case | Stack | Raw-text Exa | LLM-Summarized + Exa | faultvet Adaptive (1->2) | faultvet Deep (3-lane) |
| :--- | :--- | :---: | :---: | :---: | :---: |
| `hf-cached-download` | saved upstream | 1 \| 3 \| - \| FAIL | 1 \| 0 \| - \| FAIL | 2 \| 0 \| 967 \| FAIL | 3 \| 0 \| 1009 \| FAIL |
| `openai-proxies` | saved upstream | 1 \| 3 \| - \| PASS | 1 \| 0 \| - \| PASS | 2 \| 0 \| 873 \| PASS | 3 \| 0 \| 895 \| FAIL |
| `markupsafe-soft-unicode` | saved upstream | 1 \| 4 \| - \| FAIL | 1 \| 0 \| - \| PASS | 2 \| 0 \| 941 \| FAIL | 3 \| 0 \| 1046 \| FAIL |
| `jinja-escape` | saved upstream | 1 \| 4 \| - \| FAIL | 1 \| 0 \| - \| FAIL | 2 \| 0 \| 905 \| FAIL | 3 \| 0 \| 1083 \| FAIL |
| `urllib3-libressl` | saved upstream | 1 \| 3 \| - \| PASS | 1 \| 0 \| - \| PASS | 2 \| 0 \| 934 \| PASS | 3 \| 0 \| 993 \| PASS |
| `bcrypt-about` | saved upstream | 1 \| 4 \| - \| FAIL | 1 \| 0 \| - \| PASS | 2 \| 0 \| 875 \| PASS | 3 \| 0 \| 913 \| PASS |
| `numpy-float` | saved upstream | 1 \| 4 \| - \| FAIL | 1 \| 0 \| - \| FAIL | 2 \| 0 \| 890 \| FAIL | 3 \| 0 \| 888 \| FAIL |
| `webpack-ossl` | saved upstream | 1 \| 3 \| - \| PASS | 1 \| 0 \| - \| PASS | 2 \| 0 \| 613 \| PASS | 3 \| 0 \| 1042 \| PASS |
| `express-path-to-regexp` | saved upstream | 1 \| 3 \| - \| PASS | 1 \| 0 \| - \| PASS | 2 \| 0 \| 908 \| PASS | 3 \| 0 \| 979 \| PASS |
| `react-hooks-eslint9` | saved upstream | 1 \| 4 \| - \| FAIL | 1 \| 0 \| - \| FAIL | 2 \| 0 \| 723 \| FAIL | 3 \| 0 \| 1036 \| FAIL |
| `gulp-primordials` | saved upstream | 1 \| 4 \| - \| FAIL | 1 \| 0 \| - \| FAIL | 2 \| 0 \| 862 \| PASS | 3 \| 0 \| 1083 \| FAIL |
| `npm-optional-deps` | saved upstream | 1 \| 3 \| - \| PASS | 1 \| 0 \| - \| FAIL | 2 \| 0 \| 661 \| FAIL | 3 \| 0 \| 983 \| FAIL |
| `local-undefined-property` | saved local | 1 \| 4 \| - \| FAIL | 1 \| 0 \| - \| FAIL | 3 \| 0 \| 847 \| FAIL | 3 \| 0 \| 694 \| FAIL |
| `local-keyerror` | saved local | 1 \| 3 \| - \| FAIL | 1 \| 0 \| - \| FAIL | SC \| 0 \| 188 \| PASS | SC \| 0 \| 188 \| PASS |
| `local-custom-exception` | saved local | 1 \| 5 \| - \| FAIL | 1 \| 1 \| - \| FAIL | 3 \| 1 \| 207 \| PASS | 3 \| 1 \| 210 \| PASS |
| `local-own-type-error` | saved local | 1 \| 3 \| - \| FAIL | 1 \| 0 \| - \| FAIL | SC \| 0 \| 202 \| PASS | SC \| 0 \| 202 \| PASS |

### Decision Gate
- Saved-response approximation, not live accuracy: adaptive Hit@3 6/12; estimated stored-dataset avg cost 1.88 (2 for union, 3 after escalation). Adaptive's current surgical query cannot be inferred from this archive.
