# Four-lane offline query and privacy audit

No search was performed. These built-in smoke inputs have no ground-truth pages. Calls are known planned counts: 1 raw, 1 LLM, 0/1/2 adaptive maximum, and 0/3 deep. These are not recall or latency results.

### Aggregate Comparison

| Path | Known PII Markers in Query Proxy | Planned API Calls (Total / Avg) | Avg Tokens | Hit@3 (Upstream) | Restraint (Local) | Avg Latency (ms) | 429/Err |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Raw-text Exa | 42 | 10 (1.00) | - | n/a | n/a | - | 0 |
| LLM-Summarized + Exa | 0 | 10 (1.00) | - | n/a | n/a | - | 0 |
| faultvet Adaptive (1->2) | 0 | 18 (1.80) | - | n/a | n/a | - | 0 |
| faultvet Deep (3-lane) | 0 | 27 (2.70) | - | n/a | n/a | - | 0 |

### Per-Case Breakdown (`calls | leaks | tokens | hit`)

| Case | Stack | Raw-text Exa | LLM-Summarized + Exa | faultvet Adaptive (1->2) | faultvet Deep (3-lane) |
| :--- | :--- | :---: | :---: | :---: | :---: |
| `01-vite` | Vite | 1 \| 4 \| - \| n/a | 1 \| 0 \| - \| n/a | 2 \| 0 \| - \| n/a | 3 \| 0 \| - \| n/a |
| `02-nextjs` | Next.js | 1 \| 4 \| - \| n/a | 1 \| 0 \| - \| n/a | 2 \| 0 \| - \| n/a | 3 \| 0 \| - \| n/a |
| `03-bun` | Bun | 1 \| 5 \| - \| n/a | 1 \| 0 \| - \| n/a | 2 \| 0 \| - \| n/a | 3 \| 0 \| - \| n/a |
| `04-tsc-local` | tsc (Local) | 1 \| 5 \| - \| n/a | 1 \| 0 \| - \| n/a | SC \| 0 \| - \| n/a | SC \| 0 \| - \| n/a |
| `05-esbuild` | esbuild | 1 \| 3 \| - \| n/a | 1 \| 0 \| - \| n/a | 2 \| 0 \| - \| n/a | 3 \| 0 \| - \| n/a |
| `06-pydantic` | Pydantic | 1 \| 4 \| - \| n/a | 1 \| 0 \| - \| n/a | 2 \| 0 \| - \| n/a | 3 \| 0 \| - \| n/a |
| `07-pytorch` | PyTorch | 1 \| 3 \| - \| n/a | 1 \| 0 \| - \| n/a | 2 \| 0 \| - \| n/a | 3 \| 0 \| - \| n/a |
| `08-fastapi` | FastAPI | 1 \| 5 \| - \| n/a | 1 \| 0 \| - \| n/a | 2 \| 0 \| - \| n/a | 3 \| 0 \| - \| n/a |
| `09-uv` | uv | 1 \| 5 \| - \| n/a | 1 \| 0 \| - \| n/a | 2 \| 0 \| - \| n/a | 3 \| 0 \| - \| n/a |
| `10-importerror` | NumPy/cv2 | 1 \| 4 \| - \| n/a | 1 \| 0 \| - \| n/a | 2 \| 0 \| - \| n/a | 3 \| 0 \| - \| n/a |

### Decision Gate
- Offline plan/lint check only (not recall or latency): faultvet Adaptive known outbound PII leaks = 0, unknown audits = 0, planned avg calls = 1.80.
