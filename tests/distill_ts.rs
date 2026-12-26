//! Real colored stderr from Node, Bun, tsc, Vite, Next.js, esbuild and webpack.
//! Fixtures are tool output with user names and paths replaced by fake ones.

use faultvet::distill::{distill, ErrorSignature, LangHint, Language};
use faultvet::scrub::Scrubber;
use faultvet::{ansi, search};

macro_rules! fixture {
    ($name:literal) => {
        signature(include_str!(concat!("fixtures/", $name, ".txt")))
    };
}

fn signature(raw: &str) -> ErrorSignature {
    let (scrubbed, _) = Scrubber::new().scrub(&ansi::strip_ansi(raw));
    distill(&scrubbed, Some(LangHint::Auto), None)
}

fn packages(signature: &ErrorSignature) -> Vec<&str> {
    signature
        .upstream_targets
        .iter()
        .map(|t| t.name.as_str())
        .collect()
}

#[track_caller]
fn assert_signature(s: &ErrorSignature, code: Option<&str>, message: &str, pkgs: &[&str]) {
    assert_eq!(s.language, Language::JsTs);
    assert_eq!(s.error_code.as_deref(), code, "{s:?}");
    assert!(s.core_message.contains(message), "{s:?}");
    assert_eq!(packages(s), pkgs, "{s:?}");
    assert!(s.core_message.chars().count() <= 180);
    assert!(s.symbols.len() <= 3);
}

#[test]
fn node_missing_package() {
    let s = fixture!("node_missing");
    assert_signature(
        &s,
        Some("ERR_MODULE_NOT_FOUND"),
        "Cannot find package 'zod'",
        &["zod"],
    );
    assert!(s
        .env_signal
        .runtime
        .as_deref()
        .unwrap()
        .starts_with("node "));
}

#[test]
fn node_unexported_subpath() {
    assert_signature(
        &fixture!("node_subpath"),
        Some("ERR_PACKAGE_PATH_NOT_EXPORTED"),
        "Package subpath './jsx-dev-runtime/nope' is not defined",
        &["react"],
    );
}

#[test]
fn react_child_error_under_node_and_bun() {
    for (s, runtime) in [
        (fixture!("node_react_child"), "node "),
        (fixture!("bun_react_child"), "bun "),
    ] {
        assert_signature(
            &s,
            None,
            "Objects are not valid as a React child",
            &["react-dom"],
        );
        assert!(s
            .env_signal
            .runtime
            .as_deref()
            .unwrap()
            .starts_with(runtime));
    }
}

#[test]
fn bun_missing_package() {
    let s = fixture!("bun_missing");
    assert_signature(
        &s,
        Some("MODULE_NOT_FOUND"),
        "Cannot find package 'zod'",
        &["zod"],
    );
    assert!(s.env_signal.runtime.as_deref().unwrap().starts_with("bun "));
}

#[test]
fn tsc_type_error_names_no_package() {
    let s = fixture!("tsc");
    assert_signature(&s, Some("TS2345"), "not assignable to parameter", &[]);
    assert_eq!(s.symbols, ["SetStateAction"]);
}

#[test]
fn tsc_plain_output() {
    let s = fixture!("tsc_plain");
    assert_eq!(s.language, Language::JsTs);
    assert!(s.error_code.as_deref().unwrap().starts_with("TS"), "{s:?}");
}

#[test]
fn vite_unresolved_import() {
    assert_signature(
        &fixture!("vite_resolve"),
        Some("MODULE_NOT_FOUND"),
        "failed to resolve import \"axios\"",
        &["axios"],
    );
}

#[test]
fn vite_missing_export() {
    let s = fixture!("vite_export");
    assert_signature(
        &s,
        Some("MISSING_EXPORT"),
        "\"hydrateIds\" is not exported by",
        &["nanoid"],
    );
    assert_eq!(s.symbols, ["hydrateIds"]);
}

#[test]
fn next_missing_module() {
    assert_signature(
        &fixture!("next_missing"),
        Some("MODULE_NOT_FOUND"),
        "Can't resolve 'dayjs'",
        &["dayjs"],
    );
}

#[test]
fn next_client_component() {
    let s = fixture!("next_client");
    assert_signature(&s, None, "needs `useState`", &["next"]);
    assert_eq!(s.symbols, ["useState"]);
}

#[test]
fn esbuild_unresolved_import() {
    assert_signature(
        &fixture!("esbuild"),
        Some("MODULE_NOT_FOUND"),
        "Could not resolve \"axios\"",
        &["axios"],
    );
}

#[test]
fn webpack_resolver_trace_is_not_a_package_list() {
    assert_signature(
        &fixture!("webpack"),
        Some("MODULE_NOT_FOUND"),
        "Can't resolve 'axios'",
        &["axios"],
    );
}

#[test]
fn hydration_error() {
    let s = signature(
        "Error: Hydration failed because the server rendered HTML didn't match the client.\n\
         \x20   at throwOnHydrationMismatch (/home/jdoe/app/node_modules/react-dom/cjs/react-dom-client.development.js:5:11)\n",
    );
    assert_signature(&s, None, "Hydration failed", &["react-dom"]);
}

#[test]
fn require_of_es_module() {
    let s = signature(
        "Error [ERR_REQUIRE_ESM]: require() of ES Module /home/jdoe/app/node_modules/chalk/source/index.js from /home/jdoe/app/build.js not supported.\n\
         \x20   at Object.<anonymous> (/home/jdoe/app/build.js:3:15) {\n  code: 'ERR_REQUIRE_ESM'\n}\n",
    );
    assert_signature(
        &s,
        Some("ERR_REQUIRE_ESM"),
        "require() of ES Module",
        &["chalk"],
    );
}

#[test]
fn scoped_packages_and_runtime_frames() {
    let s = signature(
        "TypeError: fetch failed\n\
         \x20   at node:internal/deps/undici/undici:13510:13\n\
         \x20   at async_hooks (node:async_hooks:91:14)\n\
         \x20   at query (/home/jdoe/app/node_modules/.pnpm/@acme+db@1.0.0/node_modules/@scope/client/dist/index.js:9:3)\n",
    );
    assert_signature(&s, Some("TypeError"), "fetch failed", &["@scope/client"]);
}

#[test]
fn every_fixture_yields_three_clean_queries() {
    let scrubber = Scrubber::new();
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_file() {
            continue;
        }
        let path = entry.path();
        let s = signature(&std::fs::read_to_string(&path).unwrap());
        let queries = search::plan_queries(&s, &[], &scrubber);
        assert_eq!(queries.len(), 3);
        for q in queries {
            assert!(!q.query.is_empty(), "{path:?}");
            assert!(q.query.chars().count() <= 400);
            // `urllib3<1.0` is a real version bound; placeholders must be gone.
            for leak in [
                "jdoe",
                "/home/",
                "<LOCAL",
                "<SECRET",
                "<INTERNAL",
                "<PRIVATE",
                "://",
                "acme",
            ] {
                assert!(!q.query.contains(leak), "{path:?}: {}", q.query);
            }
        }
    }
}

fn native_crash(binary: &str, requirer: &str) -> ErrorSignature {
    signature(&format!(
        "Error: Cannot find module '{binary}'\nRequire stack:\n- {requirer}\n    at Module._resolveFilename (node:internal/modules/cjs/loader:1225:15)\n"
    ))
}

#[test]
fn a_dependencys_native_binary_keeps_its_file_name() {
    for (binary, requirer) in [
        (
            "../swc.linux-x64-gnu.node",
            "/home/jdoe/acme/node_modules/@swc/core/binding.js",
        ),
        (
            r"..\..\pkg-win32-x64-msvc.node",
            r"C:\Users\jdoe\acme\node_modules\pkg\lib\index.js",
        ),
    ] {
        let s = native_crash(binary, requirer);
        let name = binary.rsplit(['/', '\\']).next().unwrap();
        assert!(s.core_message.contains(name), "{s:?}");
        assert!(!s.core_message.contains(".."), "{s:?}");
        assert!(!packages(&s).contains(&name), "{s:?}");
    }
}

#[test]
fn other_native_files_stay_local_paths() {
    for (binary, requirer) in [
        // A dependency asked, but the file is named after something else.
        (
            "../secretcodec.linux-x64-gnu.node",
            "/home/jdoe/acme/node_modules/bindings/bindings.js",
        ),
        // The project asked for it, so the name is the project's.
        (
            "../secretcodec.linux-x64-gnu.node",
            "/home/jdoe/acme/src/load.js",
        ),
        // Not a platform build of anything.
        (
            "../build/Release/secretcodec.node",
            "/home/jdoe/acme/node_modules/bindings/bindings.js",
        ),
    ] {
        let s = native_crash(binary, requirer);
        assert!(!format!("{s:?}").contains("secretcodec"), "{s:?}");
    }
}

#[test]
fn vite_entry_resolution_names_the_package_and_the_plugin() {
    let s = signature(concat!(
        "✗ Build failed in 9ms\nerror during build:\n",
        "[commonjs--resolver] Failed to resolve entry for package \"left-pad\". Check its exports.\n",
    ));
    assert!(
        s.core_message.starts_with("Failed to resolve entry"),
        "{s:?}"
    );
    assert_eq!(packages(&s), ["left-pad"], "{s:?}");

    let s = signature(concat!(
        "✗ Build failed in 9ms\nerror during build:\n",
        "[vite:css] Unknown word in stylesheet\n",
    ));
    assert!(s.core_message.contains("Unknown word"), "{s:?}");
    assert_eq!(packages(&s), ["vite"], "{s:?}");
}

#[test]
fn zod_headline_is_its_first_issue() {
    let s = signature(concat!(
        "ZodError: [\n  {\n    \"code\": \"invalid_type\",\n    \"path\": [\n      \"name\"\n",
        "    ],\n    \"message\": \"Required\"\n  }\n]\n",
        "    at get error (/app/node_modules/zod/lib/types.js:55:31)\n",
    ));
    assert_signature(&s, Some("ZodError"), "invalid_type: Required", &["zod"]);
    // The field name is the user's.
    assert!(!s.core_message.contains("name"), "{s:?}");
}

#[test]
fn pnpm_unmet_peer_names_both_packages() {
    let s = signature(concat!(
        " ERR_PNPM_PEER_DEP_ISSUES  Unmet peer dependencies\n\n.\n",
        "└─┬ react-helmet-async 2.0.4\n  └── ✕ unmet peer react@^18: found 19.0.0\n",
    ));
    assert_signature(
        &s,
        Some("ERR_PNPM_PEER_DEP_ISSUES"),
        "unmet peer react@^18: found 19.0.0",
        &["react-helmet-async", "react"],
    );
    assert!(s.core_message.starts_with("unmet"), "{s:?}");
}

#[test]
fn npm_eresolve_headline_is_the_conflicting_peer() {
    let s = signature(concat!(
        "npm error code ERESOLVE\nnpm error ERESOLVE unable to resolve dependency tree\n",
        "npm error While resolving: web@1.0.0\nnpm error Found: react@19.0.0\n",
        "npm error Could not resolve dependency:\n",
        "npm error peer react@\"^18.2.0\" from react-helmet-async@2.0.4\n",
    ));
    assert_signature(
        &s,
        Some("ERESOLVE"),
        "peer react@\"^18.2.0\" from react-helmet-async@2.0.4",
        &["react-helmet-async", "react"],
    );
}

#[test]
fn bun_unresolved_import_after_a_colon() {
    let s = signature(concat!(
        "error: Could not resolve: \"hono/foo\". Maybe you need to \"bun install\"?\n",
        "    at /app/src/index.ts:1:22\n",
    ));
    assert_signature(
        &s,
        Some("MODULE_NOT_FOUND"),
        "Could not resolve: \"hono/foo\"",
        &["hono"],
    );
}

#[test]
fn symbol_names_are_length_limited() {
    let (short, long) = ("q".repeat(61), "z".repeat(62));
    let s = signature(&format!(
        "TypeError: x is wrong near `{short}` and `{long}`\n    at main (file:///app/x.js:1:1)\n"
    ));
    assert!(s.symbols.contains(&short), "{s:?}");
    assert!(!s.symbols.contains(&long), "{s:?}");
}

#[test]
fn sendgrid_keys_are_redacted() {
    let key = format!("SG.{}.{}é", "aB3_".repeat(6), "cD4-".repeat(10));
    let (scrubbed, _) = Scrubber::new().scrub(&format!("Error: mail failed with {key} set"));
    assert!(!scrubbed.contains("aB3_"), "{scrubbed}");
    assert!(!scrubbed.contains("cD4-"), "{scrubbed}");
}

/// Shapes from public issue reports that used to give a wrong headline.
mod reported_logs {
    use faultvet::distill::distill;

    fn headline(log: &str) -> String {
        distill(log, None, None).core_message
    }

    #[test]
    fn esbuilds_error_count_is_followed_by_the_error() {
        let log = "Error: Transform failed with 1 error:\n<LOCAL_PATH>:29:0: ERROR: Expected \">\" but found \"const\"\n    at failure (/x/node_modules/esbuild/lib/main.js:1649:15)\n";
        assert_eq!(
            headline(log),
            "Transform failed with 1 error: Expected \">\" but found \"const\""
        );
    }

    #[test]
    fn a_setting_named_after_errors_is_not_the_error() {
        let log = "  vite:config   dynamicImport: { warnOnError: true }\nbuild failed: chunk missing\n    at x (/x/node_modules/vite/a.js:1:1)\n";
        assert_eq!(headline(log), "build failed: chunk missing");
    }

    #[test]
    fn an_escaped_require_stack_is_not_part_of_the_message() {
        let log = r"Error: Cannot find module 'left-pad'\nRequire stack:\n- <LOCAL_PATH>\n    at x (/x/node_modules/y/a.js:1:1)";
        assert_eq!(headline(log), "Cannot find module 'left-pad'");
        assert_eq!(headline("Error: Cannot find module 'a-pkg' from main\n    at x (/x/node_modules/y/a.js:1:1)\n"), "Cannot find module 'a-pkg' from main");
    }
}
