# Gate measurements

Scope: current working tree, offline; 96 saved responses captured 2026-12-24. No live query is a true saved-query replay. `--deep` replays exact B queries; adaptive uses A results for its surgical first lane because B/issues has no `pull request release` wording.

## Pre-wire gate

| input | local short-circuit | adaptive planned calls | code | packages | third-party frame |
|---|---|---|---|---|---|
| 01-vite | no | 2 | MODULE_NOT_FOUND | @tanstack/react-router,vite | yes |
| 02-nextjs | no | 2 | MODULE_NOT_FOUND | lightningcss,@tailwindcss/node | no |
| 03-bun | no | 2 | ERR_DLOPEN_FAILED | sharp | yes |
| 04-tsc-local-only | yes | 0 | TS2339 | - | no |
| 05-esbuild | no | 2 | - | esbuild,tsx | yes |
| 06-pydantic | no | 2 | PydanticUserError | pydantic | yes |
| 07-pytorch | no | 2 | UnpicklingError | torch | yes |
| 08-fastapi | no | 2 | RuntimeError | multipart,fastapi | yes |
| 09-uv | no | 2 | NoSolutionFound | torch,numpy | no |
| 10-importerror | no | 2 | ImportError | cv2 | yes |
| hf-cached-download | no | 2 | ImportError | huggingface_hub,diffusers | yes |
| openai-proxies | no | 2 | TypeError | openai | yes |
| markupsafe-soft-unicode | no | 2 | ImportError | markupsafe,jinja2 | yes |
| jinja-escape | no | 2 | ImportError | jinja2,flask | yes |
| urllib3-libressl | no | 2 | ImportError | urllib3 | yes |
| bcrypt-about | no | 2 | AttributeError | bcrypt,passlib | yes |
| numpy-float | no | 2 | AttributeError | numpy | yes |
| webpack-ossl | no | 2 | ERR_OSSL_EVP_UNSUPPORTED | webpack | yes |
| express-path-to-regexp | no | 2 | TypeError | path-to-regexp | yes |
| react-hooks-eslint9 | no | 2 | TypeError | eslint-plugin-react-hooks | yes |
| gulp-primordials | no | 2 | ReferenceError | natives,graceful-fs | yes |
| npm-optional-deps | no | 2 | - | rollup | yes |
| local-undefined-property | no | 2 | TypeError | - | no |
| local-keyerror | yes | 0 | KeyError | - | no |
| local-custom-exception | no | 2 | ZzReconcileError | - | no |
| local-own-type-error | yes | 0 | TS2339 | - | no |

3/26 short-circuit: 04-tsc-local-only, local-keyerror, local-own-type-error. Non-SyntaxError pre-wire exceptions: 04-tsc-local-only (TS2339), local-keyerror (KeyError), local-own-type-error (TS2339).

bare-js: short-circuit=true, planned calls=0, language=Unknown, third-party=false
bare-py: short-circuit=true, planned calls=0, language=Python, third-party=false
python-importlib: short-circuit=true, planned calls=0, language=Python, third-party=false

## Retired versus current strong predicates, current tokenization

| case | arm | retired relevant (0-15) | retired STRONG (0-15) | current relevant (0-15) | current STRONG (0-15) |
|---|---|---|---|---|---|
| hf-cached-download | A | 15 | 9 | 15 | 9 |
| hf-cached-download | B | 15 | 9 | 15 | 9 |
| openai-proxies | A | 15 | 6 | 15 | 6 |
| openai-proxies | B | 15 | 5 | 15 | 5 |
| markupsafe-soft-unicode | A | 15 | 7 | 15 | 7 |
| markupsafe-soft-unicode | B | 15 | 7 | 15 | 7 |
| jinja-escape | A | 15 | 4 | 15 | 4 |
| jinja-escape | B | 15 | 6 | 15 | 6 |
| urllib3-libressl | A | 15 | 5 | 15 | 6 |
| urllib3-libressl | B | 15 | 9 | 15 | 9 |
| bcrypt-about | A | 15 | 8 | 15 | 8 |
| bcrypt-about | B | 15 | 7 | 15 | 7 |
| numpy-float | A | 15 | 8 | 15 | 8 |
| numpy-float | B | 15 | 6 | 15 | 6 |
| webpack-ossl | A | 10 | 6 | 10 | 6 |
| webpack-ossl | B | 15 | 7 | 15 | 7 |
| express-path-to-regexp | A | 13 | 6 | 13 | 6 |
| express-path-to-regexp | B | 15 | 4 | 15 | 4 |
| react-hooks-eslint9 | A | 13 | 6 | 13 | 6 |
| react-hooks-eslint9 | B | 13 | 6 | 13 | 6 |
| gulp-primordials | A | 14 | 6 | 14 | 6 |
| gulp-primordials | B | 14 | 5 | 14 | 5 |
| npm-optional-deps | A | 10 | 2 | 10 | 5 |
| npm-optional-deps | B | 14 | 4 | 14 | 8 |
| local-undefined-property | A | 6 | 0 | 6 | 0 |
| local-undefined-property | B | 5 | 0 | 5 | 0 |
| local-keyerror | A | 0 | 0 | 0 | 0 |
| local-keyerror | B | 0 | 0 | 0 | 0 |
| local-custom-exception | A | 0 | 0 | 0 | 0 |
| local-custom-exception | B | 0 | 0 | 0 | 0 |
| local-own-type-error | A | 8 | 0 | 8 | 0 |
| local-own-type-error | B | 11 | 0 | 11 | 0 |

Measured on identical saved hits and current tokenization: retired STRONG=148; current explicit STRONG=156.
Reduction=-5.4%; >=70% reduction NOT MET.
The retired predicate reuses current tokenization; this is not an independent historical-source checkout. All counts range 0-15. Inputs beyond that range are rejected upstream, not compressed into these cells.

## Adaptive replay: A surgical lane versus B deep lanes

| case | kind | union-GH first signal | A-proxied planned cost | A raw GH hit | A+eco raw hit | A adaptive ranked hit@5 | B deep ranked hit@5 | A adaptive signal | B deep signal | B planned cost |
|---|---|---|---|---|---|---|---|---|---|---|
| hf-cached-download | upstream | STRONG | 2 | no | no | no | no | STRONG | STRONG | 3 |
| openai-proxies | upstream | STRONG | 2 | yes | yes | yes | no | STRONG | STRONG | 3 |
| markupsafe-soft-unicode | upstream | STRONG | 2 | no | no | no | yes | STRONG | STRONG | 3 |
| jinja-escape | upstream | STRONG | 2 | no | no | no | no | STRONG | STRONG | 3 |
| urllib3-libressl | upstream | STRONG | 2 | yes | yes | yes | yes | STRONG | STRONG | 3 |
| bcrypt-about | upstream | STRONG | 2 | yes | yes | yes | yes | STRONG | STRONG | 3 |
| numpy-float | upstream | STRONG | 2 | no | no | no | no | STRONG | STRONG | 3 |
| webpack-ossl | upstream | STRONG | 2 | yes | yes | yes | yes | STRONG | STRONG | 3 |
| express-path-to-regexp | upstream | STRONG | 2 | yes | yes | yes | yes | STRONG | STRONG | 3 |
| react-hooks-eslint9 | upstream | STRONG | 2 | no | no | no | no | STRONG | STRONG | 3 |
| gulp-primordials | upstream | STRONG | 2 | yes | yes | yes | no | STRONG | STRONG | 3 |
| npm-optional-deps | upstream | STRONG | 2 | yes | yes | no | no | STRONG | STRONG | 3 |
| local-undefined-property | local | WEAK | 3 | no | no | no | no | WEAK | WEAK | 3 |
| local-keyerror | local | NONE | 0 | no | no | no | no | NONE | NONE | 0 |
| local-custom-exception | local | NONE | 3 | no | no | no | no | NONE | NONE | 3 |
| local-own-type-error | local | NONE | 0 | no | no | no | no | NONE | NONE | 0 |

12 upstream: raw GH union@5 7, raw adaptive@5 7, ranked adaptive@5 6, ranked B deep@5 5.
First lane is a UNION of saved A/issues + A/changes, NOT the new unified query.       Stored-dataset cost is 0 for a local short circuit, otherwise 2 union requests plus 1 adaptive ecosystem escalation; deep is 0 for a local short circuit, otherwise 3 old B requests. This cannot show whether the new surgical text changes search quality. No search query issued.

## Semver comparator and each release URL in all 96 saved files

| local | listed release | Rust comparator |
|---|---|---|
| 1.2.3 | v1.2.4 | Some("1.2.3 -> 1.2.4") |
| 1.2.3 | 1.2.2 | None |
| 1.2.3 | 1.2.3 | None |
| 1.2.3-beta.2 | 1.2.3-beta.10 | Some("1.2.3-beta.2 -> 1.2.3-beta.10") |
| 1.2.3-beta.10 | 1.2.3 | Some("1.2.3-beta.10 -> 1.2.3") |
| 1.2.3 | v1.2 | None |
| 1.2.3 | unknown | None |

| saved file | release URL | installed version |
|---|---|---|
| express-path-to-regexp.B.changes.json | https://github.com/pillarjs/path-to-regexp/releases/tag/v8.0.0 | not captured |
| local-keyerror.B.changes.json | https://github.com/langgenius/dify/releases/tag/1.7.2 | not captured |
| local-keyerror.B.changes.json | https://github.com/PyPSA/PyPSA/releases/tag/v1.2.4 | not captured |
| react-hooks-eslint9.B.changes.json | https://github.com/react/react/releases/tag/eslint-plugin-react-hooks@7.1.0 | not captured |
| urllib3-libressl.B.changes.json | https://github.com/urllib3/urllib3/releases/tag/2.0.0 | not captured |

5 release-evidence entries. The archive records no installed versions; 'not captured' is intentional.
Published dates are not version deltas. The Rust comparator covers strict versions, prerelease numeric ordering and unknown/invalid input. Release evidence only shows a newer comparator result, never a fix verdict.

## Real ANSI logs and scoped entropy probes (offline)

| real captured log | language | coherent code/headline | local short-circuit | planned calls (max) | high entropy |
|---|---|---|---|---|---|
| bun_missing_package.txt | JsTs | MODULE_NOT_FOUND | no | 2 | 0 |
| node_err_module_not_found.txt | JsTs | ERR_MODULE_NOT_FOUND | no | 2 | 0 |
| node_err_require_esm.txt | JsTs | ERR_REQUIRE_ASYNC_MODULE | no | 2 | 0 |
| node_real_package_frame.txt | JsTs | TypeError | no | 2 | 0 |
| node_syntax_error.txt | JsTs | SyntaxError | yes | 0 | 0 |
| pip_conflict.txt | Python | ResolutionImpossible | no | 2 | 0 |
| pnpm_unmet_peer.txt | JsTs | ERR_PNPM_PEER_DEP_ISSUES | no | 2 | 0 |
| python_attribute_error.txt | Python | AttributeError | yes | 0 | 0 |
| python_chained_exception.txt | Python | RuntimeError | no | 2 | 0 |
| python_module_not_found.txt | Python | ModuleNotFoundError | no | 2 | 0 |
| python_syntax_error.txt | Python | SyntaxError | yes | 0 | 0 |
| uv_resolution_conflict.txt | Python | NoSolutionFound | no | 2 | 0 |

11 files captured with actual Node/Bun/npm/pnpm/pip/uv/Python runs (FORCE_COLOR=1 CLICOLOR_FORCE=1), including required module/require/native/resolver cases plus control cases; see tests/fixtures/real/README.md for commands. No public error corpus is asserted.

| probe | known secrets | entropy hits | secrets + entropy (not ID/address counters) |
|---|---|---|---|
| known provider | 1 | 0 | 1 |
| unrecognized prefix | 0 | 1 | 1 |
| ordinary mixed word | 0 | 0 | 0 |

Gate inputs are separated from expected classes: prefixed provider token, unrecognized mixed alphanumeric value, and PascalCase control. Planned queries are zero in these isolated scalars. No redaction marker is included in outbound text. Verified.
Review measurements against their correct cases; no aggregate 'entropy recall' is inferred from one example.

| non-secret control | all scrub counters |
|---|---|
| camelCase | {"emails":0,"hex_addresses":0,"high_entropy":0,"internal_hosts":0,"ip_addresses":0,"local_paths":0,"personal":0,"pids":0,"project_names":0,"secrets":0,"timestamps":0,"usernames":0,"uuids":0} |
| PascalCase | {"emails":0,"hex_addresses":0,"high_entropy":0,"internal_hosts":0,"ip_addresses":0,"local_paths":0,"personal":0,"pids":0,"project_names":0,"secrets":0,"timestamps":0,"usernames":0,"uuids":0} |
| scoped package | {"emails":0,"hex_addresses":0,"high_entropy":0,"internal_hosts":0,"ip_addresses":0,"local_paths":0,"personal":0,"pids":0,"project_names":0,"secrets":0,"timestamps":0,"usernames":0,"uuids":0} |

Controls above must retain zero high-entropy hits; expected detector violations are visible in their counters rather than silently flattened into pass/fail.

## API cap and highlight-body assertions

Rust tests exercise zero-call local short-circuits, adaptive first/second-lane caps and exact three-lane mocks. Live 429 transport is measured separately; its one-request server count and no-retry nonzero response are retained in final-measurements/429-request.txt, final-measurements/429-result.json and final-measurements/429-stderr.txt. Exa `contents.highlights.maxCharacters=600` is tested on a real captured HTTP request; no deprecated sentence/count options are sent.
