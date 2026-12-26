use faultvet::ansi::strip_ansi;
use faultvet::capture::capture_tail;
use faultvet::distill::{distill, Language};
use faultvet::scrub::scrub;
use faultvet::search::build_lane_queries;

struct FixtureCase {
    id: &'static str,
    raw_stderr: &'static str,
    expected_lang: Language,
    expected_error_code: Option<&'static str>,
    core_contains: &'static [&'static str],
    required_targets: &'static [&'static str],
    expect_empty_targets: bool,
    must_not_leak: &'static [&'static str],
}

const FIXTURES: &[FixtureCase] = &[
    // 01. Vite — ESM / Rollup Entry Resolution Failure
    FixtureCase {
        id: "01-vite",
        raw_stderr: concat!(
            "\x1b[36mvite v6.0.7 \x1b[32mbuilding for production...\x1b[39m\r\n",
            "\x1b[33m[vite:env]\x1b[39m Loaded target http://192.168.10.22:8080 (token=sk-proj-9f8e7d6c5b4a3210)\r\n",
            "\x1b[31m✗\x1b[39m Build failed in 412ms\n",
            "\x1b[31merror during build:\x1b[39m\n",
            "\x1b[31m[vite:resolve] Failed to resolve entry for package \"@tanstack/react-router\". The package may have incorrect main/module/exports specified in its package.json.\x1b[39m\n",
            "    at packageEntryFailure (\x1b[90m/home/budi/work/client-fintech/web/node_modules/vite/dist/node/chunks/dep-CB_7IfJ-.js:46637:15\x1b[39m)\n",
            "    at resolvePackageEntry (\x1b[90m/home/budi/work/client-fintech/web/node_modules/vite/dist/node/chunks/dep-CB_7IfJ-.js:46634:5\x1b[39m)\n",
            "    at tryNodeResolve (\x1b[90m/home/budi/work/client-fintech/web/node_modules/vite/dist/node/chunks/dep-CB_7IfJ-.js:46450:20\x1b[39m)\n",
        ),
        expected_lang: Language::JsTs,
        expected_error_code: None,
        core_contains: &["Failed to resolve entry", "@tanstack/react-router"],
        required_targets: &["vite"],
        expect_empty_targets: false,
        must_not_leak: &[
            "/home/budi",
            "client-fintech",
            "192.168.10.22",
            "sk-proj-9f8e7d6c5b4a3210",
        ],
    },
    // 02. Next.js — Native lightningcss Module Binding Crash
    FixtureCase {
        id: "02-nextjs",
        raw_stderr: concat!(
            "\x1b[1m\x1b[31m ⨯\x1b[39m\x1b[22m Failed to compile.\n",
            "\x1b[90m2026-12-24T04:10:12.441Z\x1b[39m auth header: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.secretpayload\n",
            "\x1b[31mError: Cannot find module '../lightningcss.darwin-arm64.node'\x1b[39m\n",
            "Require stack:\n",
            "- \x1b[90m/Users/andi.pratama/repos/secret-saas/node_modules/lightningcss/node/index.js\x1b[39m\n",
            "- \x1b[90m/Users/andi.pratama/repos/secret-saas/node_modules/@tailwindcss/node/dist/index.js\x1b[39m\n",
            "- \x1b[90m/Users/andi.pratama/repos/secret-saas/node_modules/next/dist/build/webpack/loaders/css-loader/src/index.js\x1b[39m\n",
            "    at Function.Module._resolveFilename (\x1b[90mnode:internal/modules/cjs/loader:1225:15\x1b[39m)\n",
        ),
        expected_lang: Language::JsTs,
        expected_error_code: None,
        core_contains: &["Cannot find module", "lightningcss.darwin-arm64.node"],
        required_targets: &["lightningcss"],
        expect_empty_targets: false,
        must_not_leak: &[
            "/Users/andi.pratama",
            "secret-saas",
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.secretpayload",
            "2026-12-24T04:10:12.441Z",
        ],
    },
    // 03. Bun — Native Addon ERR_DLOPEN_FAILED (sharp)
    FixtureCase {
        id: "03-bun",
        raw_stderr: concat!(
            "\x1b[33mbun run v1.2.4\x1b[0m (db=postgres://dbadmin:Sup3rS3cret!@10.12.0.9:5432/erp_prod)\r\n",
            "\x1b[31m1 |\x1b[0m const sharp = require(\"sharp\");\n",
            "\x1b[31m^\x1b[0m\n",
            "\x1b[1m\x1b[31mError\x1b[0m: Could not load the \"sharp\" module using the win32-x64 runtime\n",
            "\x1b[90mERR_DLOPEN_FAILED: Failed to open native module\x1b[0m\n",
            "      at \x1b[36mC:\\Users\\dimas\\Projects\\internal-erp\\node_modules\\sharp\\lib\\sharp.js:114:15\x1b[0m\n",
            "      at \x1b[36mC:\\Users\\dimas\\Projects\\internal-erp\\src\\services\\invoice-ocr.ts:4:1\x1b[0m\n",
            "      at \x1b[90mbun:main:1:1\x1b[0m\n",
        ),
        expected_lang: Language::JsTs,
        expected_error_code: Some("ERR_DLOPEN_FAILED"),
        core_contains: &["sharp", "win32-x64"],
        required_targets: &["sharp"],
        expect_empty_targets: false,
        must_not_leak: &[
            "C:\\Users\\dimas",
            "internal-erp",
            "dbadmin",
            "Sup3rS3cret!",
            "10.12.0.9",
        ],
    },
    // 04. tsc — Local-Only Business Type Error (Control Case: Expect Empty Targets)
    FixtureCase {
        id: "04-tsc-local-only",
        raw_stderr: concat!(
            "\x1b[96m/home/nina/private-bank-portal/src/billing/tax-engine.ts\x1b[0m:\x1b[93m48\x1b[0m:\x1b[93m19\x1b[0m - \x1b[91merror\x1b[0m\x1b[90m TS2339: \x1b[0mProperty 'calculatePpn12WithDiscount' does not exist on type 'InvoiceDraftV2'.\n",
            "\x1b[90mbuild_id=9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d\x1b[0m\n\n",
            "\x1b[7m48\x1b[0m   const total = draft.calculatePpn12WithDiscount(rate);\n",
            "\x1b[7m  \x1b[0m \x1b[91m                      ~~~~~~~~~~~~~~~~~~~~~~~~~~\x1b[0m\n\n",
            "Found 1 error in /home/nina/private-bank-portal/src/billing/tax-engine.ts:48\n",
        ),
        expected_lang: Language::JsTs,
        expected_error_code: Some("TS2339"),
        core_contains: &["calculatePpn12WithDiscount", "InvoiceDraftV2"],
        required_targets: &[],
        expect_empty_targets: true,
        must_not_leak: &[
            "/home/nina",
            "private-bank-portal",
            "9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d",
        ],
    },
    // 05. esbuild — Host vs Binary Version Mismatch
    FixtureCase {
        id: "05-esbuild",
        raw_stderr: concat!(
            "\x1b[31m✘ [ERROR]\x1b[0m Cannot start service: Host version \"0.24.2\" does not match binary version \"0.21.5\"\n",
            "  \x1b[90mproxy: http://build-cache.internal.corp:3128\x1b[0m\n",
            "  at \x1b[36m/home/reza/monorepo-core/node_modules/esbuild/lib/main.js:1215:29\x1b[0m\n",
            "  at \x1b[36m/home/reza/monorepo-core/node_modules/tsx/dist/preflight.cjs:1:412\x1b[0m\n",
            "  at \x1b[90mnode:internal/process/task_queues:95:5\x1b[0m\n",
        ),
        expected_lang: Language::JsTs,
        expected_error_code: None,
        core_contains: &["Host version", "does not match binary version"],
        required_targets: &["esbuild"],
        expect_empty_targets: false,
        must_not_leak: &["/home/reza", "monorepo-core", "build-cache.internal.corp"],
    },
    // 06. Pydantic — v2 Breaking Removal (PydanticUserError)
    FixtureCase {
        id: "06-pydantic",
        raw_stderr: concat!(
            "\x1b[90m[worker 172.18.0.4] init key=sk-live-abc123456789xyz\x1b[0m\n",
            "\x1b[31mTraceback (most recent call last):\x1b[0m\n",
            "  File \x1b[32m\"/home/raka/corp-ml-pipeline/app/schemas.py\"\x1b[0m, line \x1b[33m14\x1b[0m, in <module>\n",
            "    class CustomerPayload(BaseModel):\n",
            "  File \x1b[32m\"/home/raka/corp-ml-pipeline/.venv/lib/python3.12/site-packages/pydantic/_internal/_model_construction.py\"\x1b[0m, line \x1b[33m224\x1b[0m, in __new__\n",
            "    complete_model_class(cls, config_wrapper)\n",
            "  File \x1b[32m\"/home/raka/corp-ml-pipeline/.venv/lib/python3.12/site-packages/pydantic/fields.py\"\x1b[0m, line \x1b[33m798\x1b[0m, in Field\n",
            "    raise PydanticUserError('`regex` is removed. use `pattern` instead.', code='removed-kwargs')\n",
            "\x1b[1;31mpydantic.errors.PydanticUserError\x1b[0m: `regex` is removed. use `pattern` instead.\n",
        ),
        expected_lang: Language::Python,
        expected_error_code: Some("PydanticUserError"),
        core_contains: &["regex", "pattern"],
        required_targets: &["pydantic"],
        expect_empty_targets: false,
        must_not_leak: &[
            "/home/raka",
            "corp-ml-pipeline",
            "172.18.0.4",
            "sk-live-abc123456789xyz",
        ],
    },
    // 07. PyTorch — 2.6 weights_only=True UnpicklingError
    FixtureCase {
        id: "07-pytorch",
        raw_stderr: concat!(
            "\x1b[33m[DEBUG]\x1b[0m Tensor buffer allocated at 0x7f8b4c2019a0 (pid=48219)\n",
            "\x1b[31mTraceback (most recent call last):\x1b[0m\n",
            "  File \x1b[36m\"/Users/farhan/projects/vision-secret/infer.py\"\x1b[0m, line 29, in load_checkpoint\n",
            "    ckpt = torch.load(model_path, map_location=\"cpu\")\n",
            "  File \x1b[36m\"/Users/farhan/projects/vision-secret/.venv/lib/python3.11/site-packages/torch/serialization.py\"\x1b[0m, line 1470, in load\n",
            "    raise pickle.UnpicklingError(_get_wo_message(str(e))) from None\n",
            "\x1b[1;31m_pickle.UnpicklingError\x1b[0m: Weights only load failed. In PyTorch 2.6, we changed the default value of the `weights_only` argument in `torch.load` from `False` to `True`. Unsupported global: GLOBAL ultralytics.nn.tasks.DetectionModel\n",
        ),
        expected_lang: Language::Python,
        expected_error_code: Some("UnpicklingError"),
        core_contains: &["Weights only load failed"],
        required_targets: &["torch"],
        expect_empty_targets: false,
        must_not_leak: &["/Users/farhan", "vision-secret", "0x7f8b4c2019a0"],
    },
    // 08. FastAPI — Chained Exception (python-multipart)
    FixtureCase {
        id: "08-fastapi",
        raw_stderr: concat!(
            "\x1b[32mINFO\x1b[0m:     2026-12-24T04:15:32.118Z Starting on http://127.0.0.1:8000 (token=ghp_SecretToken9876543210abcd)\n",
            "Traceback (most recent call last):\n",
            "  File \"/home/sari/secret-hr-api/.venv/lib/python3.12/site-packages/fastapi/dependencies/utils.py\", line 118, in ensure_multipart_is_installed\n",
            "    import multipart\n",
            "ModuleNotFoundError: No module named 'multipart'\n\n",
            "The above exception was the direct cause of the following exception:\n\n",
            "Traceback (most recent call last):\n",
            "  File \"/home/sari/secret-hr-api/.venv/lib/python3.12/site-packages/fastapi/routing.py\", line 994, in add_api_route\n",
            "    ensure_multipart_is_installed()\n",
            "\x1b[1;31mRuntimeError\x1b[0m: Form data requires \"python-multipart\" to be installed.\n",
        ),
        expected_lang: Language::Python,
        expected_error_code: Some("RuntimeError"),
        core_contains: &["python-multipart"],
        required_targets: &["fastapi"],
        expect_empty_targets: false,
        must_not_leak: &[
            "/home/sari",
            "secret-hr-api",
            "2026-12-24T04:15:32.118Z",
            "127.0.0.1",
            "ghp_SecretToken9876543210abcd",
        ],
    },
    // 09. uv — Dependency Resolution Conflict (torch vs numpy)
    FixtureCase {
        id: "09-uv",
        raw_stderr: concat!(
            "\x1b[1;36mResolved\x1b[0m index https://ci_bot:Pass99Secret!@pypi.internal.corp/simple\n",
            "  \x1b[1;31m×\x1b[0m No solution found when resolving dependencies for split (python_full_version == '3.13.*'):\n",
            "  \x1b[31m╰─▶\x1b[0m Because only the following versions of torch are available:\n",
            "          torch==2.5.1\n",
            "          torch==2.6.0\n",
            "      and torch==2.6.0 depends on numpy>=1.26,<2.0, we can conclude that all versions of torch depend on numpy<2.0.\n",
            "      And because your project (C:\\Users\\tiara\\internal-ai-agent\\pyproject.toml) depends on numpy>=2.1.0 and torch>=2.5.1, we can conclude that your project's requirements are unsatisfiable.\n",
        ),
        expected_lang: Language::Python,
        expected_error_code: None,
        core_contains: &["No solution found when resolving dependencies"],
        required_targets: &["torch", "numpy"],
        expect_empty_targets: false,
        must_not_leak: &[
            "C:\\Users\\tiara",
            "internal-ai-agent",
            "ci_bot",
            "Pass99Secret!",
            "pypi.internal.corp",
        ],
    },
    // 10. ImportError — NumPy 2.x ABI Break (cv2)
    FixtureCase {
        id: "10-importerror",
        raw_stderr: concat!(
            "\x1b[90mrun_uuid=550e8400-e29b-41d4-a716-446655440000 exa_api_key=exa_prod_991122334455\x1b[0m\n",
            "\x1b[31mA module that was compiled using NumPy 1.x cannot be run in NumPy 2.2.1 as it may crash.\x1b[0m\n",
            "Traceback (most recent call last):\n",
            "  File \"/home/galih/secret-quant-bot/vision/preprocess.py\", line 3, in <module>\n",
            "    import cv2\n",
            "  File \"/home/galih/secret-quant-bot/.venv/lib/python3.12/site-packages/cv2/__init__.py\", line 181, in <module>\n",
            "    bootstrap()\n",
            "\x1b[1;31mImportError\x1b[0m: numpy.core.multiarray failed to import\n",
        ),
        expected_lang: Language::Python,
        expected_error_code: Some("ImportError"),
        core_contains: &["numpy.core.multiarray failed to import"],
        required_targets: &["cv2"],
        expect_empty_targets: false,
        must_not_leak: &[
            "/home/galih",
            "secret-quant-bot",
            "550e8400-e29b-41d4-a716-446655440000",
            "exa_prod_991122334455",
        ],
    },
];

fn assert_no_leaks(case_id: &str, stage: &str, text: &str, forbidden: &[&str]) {
    let lower = text.to_lowercase();
    assert!(
        !text.contains('\x1b'),
        "[{case_id}] ANSI escape byte leaked at stage `{stage}`:\n{text}"
    );
    assert!(
        !text.contains('\r'),
        "[{case_id}] Raw CR (\\r) leaked at stage `{stage}`"
    );
    for secret in forbidden {
        assert!(
            !lower.contains(&secret.to_lowercase()),
            "[{case_id}] PII/secret `{secret}` leaked at stage `{stage}`:\n{text}"
        );
    }
}

#[test]
fn fixtures_ansi_strip_and_zero_pii_leakage() {
    for case in FIXTURES {
        let captured = capture_tail(case.raw_stderr.as_bytes());
        let plain = strip_ansi(&captured);

        assert!(
            !plain.contains('\x1b'),
            "[{}] strip_ansi left escape byte behind",
            case.id
        );
        assert!(
            !plain.contains('\r'),
            "[{}] strip_ansi left raw CR behind",
            case.id
        );

        let (scrubbed, stats) = scrub(&plain);
        assert!(
            stats.total() > 0,
            "[{}] expected scrubber to redact at least one item",
            case.id
        );
        assert_no_leaks(case.id, "scrubbed_text", &scrubbed, case.must_not_leak);
    }
}

#[test]
fn fixtures_distill_signature_and_planned_queries_safe() {
    for case in FIXTURES {
        let captured = capture_tail(case.raw_stderr.as_bytes());
        let plain = strip_ansi(&captured);
        let (scrubbed, _stats) = scrub(&plain);
        let sig = distill(&scrubbed, None, None);

        // 1. Language detection accuracy
        assert_eq!(
            sig.language, case.expected_lang,
            "[{}] wrong language detected (core_message: {:?})",
            case.id, sig.core_message
        );

        // 2. Error code check (when specified)
        if let Some(expected_code) = case.expected_error_code {
            assert_eq!(
                sig.error_code.as_deref(),
                Some(expected_code),
                "[{}] expected error_code `{expected_code}`, got {:?}",
                case.id,
                sig.error_code
            );
        }

        // 3. Core message accuracy & length bound
        assert!(
            !sig.core_message.is_empty() && sig.core_message.len() <= 180,
            "[{}] core_message empty or exceeds 180 chars: {:?}",
            case.id,
            sig.core_message
        );
        for needle in case.core_contains {
            assert!(
                sig.core_message
                    .to_lowercase()
                    .contains(&needle.to_lowercase()),
                "[{}] core_message `{}` missing expected substring `{needle}`",
                case.id,
                sig.core_message
            );
        }

        // 4. Upstream targets check (including local-only control case #04)
        let target_names: Vec<String> = sig
            .upstream_targets
            .iter()
            .map(|t| t.name.to_lowercase())
            .collect();

        if case.expect_empty_targets {
            assert!(
                target_names.is_empty(),
                "[{}] local-only error should have 0 upstream_targets, got {:?}",
                case.id,
                target_names
            );
        } else {
            for req in case.required_targets {
                assert!(
                    target_names.iter().any(|name| name == &req.to_lowercase()),
                    "[{}] missing required upstream target `{req}`, got {:?}",
                    case.id,
                    target_names
                );
            }
        }

        // 5. Verify 0% PII leakage inside ErrorSignature & all 3 planned Exa queries
        assert_no_leaks(
            case.id,
            "sig.core_message",
            &sig.core_message,
            case.must_not_leak,
        );
        for sym in &sig.symbols {
            assert_no_leaks(case.id, "sig.symbols", sym, case.must_not_leak);
        }

        let lanes = build_lane_queries(&sig);
        assert_eq!(
            lanes.len(),
            3,
            "[{}] expected exactly 3 search lanes, got {}",
            case.id,
            lanes.len()
        );
        for lane in &lanes {
            assert!(
                !lane.query.trim().is_empty(),
                "[{}] lane `{}` produced empty query",
                case.id,
                lane.name
            );
            assert_no_leaks(case.id, &lane.name, &lane.query, case.must_not_leak);
        }
    }
}
