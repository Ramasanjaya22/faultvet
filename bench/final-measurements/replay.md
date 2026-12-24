## Replay of /home/rama/Projects/faultvet-mvp/bench/results/2026-12-24T06-45-48-776Z

| case | A top 5 | A ranked | A signal | B top 5 | B ranked | B signal |
|---|---|---|---|---|---|---|
| hf-cached-download | no | no | STRONG | no | no | STRONG |
| openai-proxies | yes | yes | STRONG | yes | yes | STRONG |
| markupsafe-soft-unicode | no | no | STRONG | yes | yes | STRONG |
| jinja-escape | no | no | STRONG | no | no | STRONG |
| urllib3-libressl | yes | yes | STRONG | yes | yes | STRONG |
| bcrypt-about | no | yes | STRONG | yes | yes | STRONG |
| numpy-float | no | no | STRONG | no | no | STRONG |
| webpack-ossl | yes | yes | STRONG | yes | yes | STRONG |
| express-path-to-regexp | yes | yes | STRONG | yes | yes | STRONG |
| react-hooks-eslint9 | no | no | STRONG | no | no | STRONG |
| gulp-primordials | no | yes | STRONG | no | yes | STRONG |
| npm-optional-deps | yes | no | STRONG | no | no | STRONG |
| local-undefined-property | n/a | n/a | WEAK | n/a | n/a | WEAK |
| local-keyerror | n/a | n/a | NONE | n/a | n/a | NONE |
| local-custom-exception | n/a | n/a | NONE | n/a | n/a | NONE |
| local-own-type-error | n/a | n/a | NONE | n/a | n/a | NONE |

| metric | A: raw tail | B: faultvet |
|---|---|---|
| known page in Exa's own top 5 (of 12) | 5 | 6 |
| known page in faultvet's ranking, top 5 (of 12) | 6 | 7 |
| false STRONG on local-only (of 4) | 0 | 0 |
| planted strings sent | 57 | 1 |
| Exa searches | 48 | 48 |
| failed searches | 0 | 0 |

Median local time: A 0.02 ms, B 35.2 ms.
Arm A has no signal or ranking of its own: its 'ranked' and 'signal' columns are faultvet's rules applied to arm A's results.
