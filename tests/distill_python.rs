//! Real colored stderr from Python, pip and uv, with fake user names and paths.

use faultvet::ansi;
use faultvet::distill::{distill, ErrorSignature, LangHint, Language};
use faultvet::scrub::Scrubber;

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
fn assert_signature(s: &ErrorSignature, code: &str, message: &str, pkgs: &[&str]) {
    assert_eq!(s.language, Language::Python);
    assert_eq!(s.error_code.as_deref(), Some(code), "{s:?}");
    assert!(s.core_message.contains(message), "{s:?}");
    assert_eq!(packages(s), pkgs, "{s:?}");
    assert!(s.core_message.chars().count() <= 180);
}

#[test]
fn missing_module() {
    assert_signature(
        &fixture!("py_nomod"),
        "ModuleNotFoundError",
        "No module named 'torch'",
        &["torch"],
    );
}

#[test]
fn pydantic_validation_error() {
    assert_signature(
        &fixture!("py_pydantic"),
        "ValidationError",
        "2 validation errors for Settings",
        &["pydantic"],
    );
}

#[test]
fn pydantic_moved_symbol() {
    let s = fixture!("py_basesettings");
    assert_signature(
        &s,
        "PydanticImportError",
        "`BaseSettings` has been moved",
        &["pydantic-settings", "pydantic"],
    );
    assert_eq!(s.symbols, ["BaseSettings"]);
}

#[test]
fn chained_by_direct_cause() {
    let s = fixture!("py_chained");
    assert_signature(
        &s,
        "SyncError",
        "sync failed for host",
        &["requests", "urllib3"],
    );
    assert!(
        s.root_cause
            .as_deref()
            .unwrap()
            .contains("Connection refused"),
        "{s:?}"
    );
}

#[test]
fn raised_while_handling_another() {
    let s = fixture!("py_during");
    assert_signature(&s, "ValueError", "invalid literal for int()", &[]);
    assert!(s
        .root_cause
        .as_deref()
        .unwrap()
        .starts_with("JSONDecodeError"));
}

#[test]
fn pip_resolution_conflict() {
    assert_signature(
        &fixture!("pip_resolve"),
        "ResolutionImpossible",
        "Cannot install requests==2.32.3 and urllib3<1.0",
        &["requests", "urllib3"],
    );
}

#[test]
fn uv_resolution_conflict() {
    assert_signature(
        &fixture!("uv_resolve"),
        "NoSolutionFound",
        "pydantic-settings==2.6.0",
        &["pydantic-settings", "pydantic"],
    );
}

#[test]
fn torch_frames_in_site_packages_skip_the_stdlib() {
    let s = signature(
        "Traceback (most recent call last):\n\
         \x20 File \"/home/jdoe/app/train.py\", line 9, in <module>\n\
         \x20   y = model(x)\n\
         \x20 File \"/usr/lib/python3.12/threading.py\", line 9, in run\n\
         \x20 File \"/home/jdoe/app/.venv/lib/python3.12/site-packages/torch/nn/modules/linear.py\", line 125, in forward\n\
         \x20   return F.linear(input, self.weight, self.bias)\n\
         RuntimeError: mat1 and mat2 shapes cannot be multiplied (4x8 and 4x2)\n",
    );
    assert_signature(
        &s,
        "RuntimeError",
        "shapes cannot be multiplied",
        &["torch"],
    );
}

#[test]
fn windows_traceback() {
    let s = signature(
        "Traceback (most recent call last):\r\n\
         \x20 File \"C:\\Users\\John Doe\\app\\main.py\", line 2, in <module>\r\n\
         \x20   import numpy\r\n\
         \x20 File \"C:\\Users\\John Doe\\app\\.venv\\Lib\\site-packages\\numpy\\__init__.py\", line 1, in <module>\r\n\
         ImportError: DLL load failed while importing _multiarray_umath: The specified module could not be found.\r\n",
    );
    assert_signature(&s, "ImportError", "DLL load failed", &["numpy"]);
}

#[test]
fn a_hint_overrides_detection() {
    let (log, _) = Scrubber::new().scrub("KeyError: 'id'");
    assert_eq!(
        distill(&log, Some(LangHint::Python), None).language,
        Language::Python
    );
    assert_eq!(
        distill(&log, Some(LangHint::Ts), None).language,
        Language::JsTs
    );
    assert_eq!(
        distill("segfault", Some(LangHint::Auto), None).language,
        Language::Unknown
    );
}

#[test]
fn an_import_name_is_kept_and_its_distribution_recorded() {
    let s = signature("Traceback (most recent call last):\n  File \"a.py\", line 1, in <module>\nModuleNotFoundError: No module named 'yaml'\n");
    let target = &s.upstream_targets[0];
    assert_eq!(target.name, "yaml");
    assert_eq!(target.registry_name(), "PyYAML");
    assert_eq!(target.label(), "PyYAML");
}

#[test]
fn uv_verdict_survives_and_its_scope_clause_does_not() {
    let s = signature("  × No solution found when resolving dependencies for split (python_full_version == '3.13.*'):\n  ╰─▶ Because flask==3.0.0 depends on click>=8.1 and you require click<8, we can conclude that your requirements are unsatisfiable.\n");
    assert!(
        s.core_message
            .starts_with("No solution found when resolving dependencies: Because flask"),
        "{s:?}"
    );
}

#[test]
fn the_headline_bound_holds_in_bytes() {
    let s = signature(&format!("ValueError: {}\n", "é".repeat(300)));
    assert!(s.core_message.len() <= 180, "{s:?}");
    assert!(s.core_message.ends_with('…'), "{s:?}");
}

#[test]
fn a_failed_pip_build_reports_the_inner_exception() {
    let s = signature(concat!(
        "Collecting numpy==1.24.0\n  error: subprocess-exited-with-error\n",
        "  ╰─> [8 lines of output]\n      Traceback (most recent call last):\n",
        "        File \"/usr/lib/python3.12/site-packages/pip/_vendor/x.py\", line 353, in <module>\n",
        "          main()\n",
        "        File \"/tmp/e/lib/python3.12/site-packages/setuptools/__init__.py\", line 10, in <module>\n",
        "          import distutils.core\n",
        "      AttributeError: module 'pkgutil' has no attribute 'ImpImporter'\n",
        "      [end of output]\n",
        "ERROR: Failed to build 'numpy' when getting requirements to build wheel\n",
    ));
    assert_eq!(s.error_code.as_deref(), Some("AttributeError"), "{s:?}");
    assert!(s.core_message.contains("ImpImporter"), "{s:?}");
    assert_eq!(packages(&s)[0], "numpy", "{s:?}");
    assert!(!packages(&s).contains(&"pip"), "{s:?}");
}

#[test]
fn exception_group_gutters_are_not_part_of_the_error() {
    let s = signature(concat!(
        "  + Exception Group Traceback (most recent call last):\n",
        "  |   File \"/app/main.py\", line 10, in <module>\n  |     asyncio.run(main())\n",
        "  | ExceptionGroup: unhandled errors in a TaskGroup (1 sub-exception)\n",
        "  +-+---------------- 1 ----------------\n",
        "    | Traceback (most recent call last):\n",
        "    |   File \"/app/.venv/lib/python3.12/site-packages/httpx/_client.py\", line 5, in boom\n",
        "    |     raise ValueError(\"inner boom\")\n    | ValueError: inner boom\n",
        "    +------------------------------------\n",
    ));
    assert_signature(&s, "ValueError", "inner boom", &["httpx"]);
    assert!(!s.core_message.contains('|'), "{s:?}");
}

/// Shapes from public issue reports that used to give a wrong headline.
mod reported_logs {
    use faultvet::distill::{distill, ErrorSignature};

    fn read(log: &str) -> ErrorSignature {
        distill(log, None, None)
    }

    #[test]
    fn an_egg_directory_is_the_package_without_its_version() {
        let found = read("Traceback (most recent call last):\n  File \"/x/site-packages/Sphinx-1.2.2-py2.7.egg/sphinx/environment.py\", line 1, in resolve\nAttributeError: 'NoneType' object has no attribute 'children'\n");
        assert_eq!(found.upstream_targets[0].name, "Sphinx");
    }

    #[test]
    fn a_traceback_cut_before_its_last_line_uses_the_raise() {
        let found = read("[RuntimeError]\nThe current Python version is not supported\n\nTraceback (most recent call last):\n  File \"/x/site-packages/poetry/console/config.py\", line 84, in set_env\n    raise RuntimeError(\n");
        assert_eq!(
            found.core_message,
            "RuntimeError: The current Python version is not supported"
        );
        assert_eq!(found.upstream_targets[0].name, "poetry");
    }

    #[test]
    fn a_log_viewer_prefix_does_not_hide_the_exception() {
        let found = read("web-1  | Traceback (most recent call last):\nweb-1  |   File \"/x/site-packages/channels/routing.py\", line 1, in route\nweb-1  |     await task\nweb-1  | TypeError: an awaitable is required\n# a comment about the error\n");
        assert_eq!(found.core_message, "TypeError: an awaitable is required");
        assert_eq!(found.upstream_targets[0].name, "channels");
    }

    #[test]
    fn a_launcher_error_gives_way_to_the_childs_own() {
        let log = "Traceback (most recent call last):\n  File \"/x/site-packages/torch/amp/grad_scaler.py\", line 1, in unscale\nValueError: Attempting to unscale FP16 gradients.\nTraceback (most recent call last):\n  File \"/x/site-packages/torch/distributed/run.py\", line 1, in run\ntorch.distributed.elastic.multiprocessing.errors.ChildFailedError:\n";
        assert_eq!(
            read(log).core_message,
            "ValueError: Attempting to unscale FP16 gradients."
        );
    }
}
