//! Runs the real `br` binary, as a user would.

use std::process::Command;

#[test]
fn probe_json_is_valid_and_succeeds() {
    let out = Command::new(env!("CARGO_BIN_EXE_br"))
        .args(["probe", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();

    assert!(report["clock"]["frequencyHz"].as_u64().unwrap() >= 1_000_000);
    for section in ["dpi", "displays", "windows"] {
        assert!(report.get(section).is_some(), "missing section {section}");
    }

    if cfg!(windows) {
        // The manifest embedded by build.rs makes the process per-monitor v2
        // aware before `main` runs; nothing should need to change it.
        assert_eq!(report["dpi"]["awareness"], "per_monitor_v2");
        assert_eq!(
            report["dpi"]["changedAtRuntime"], false,
            "manifest not embedded: {}",
            report["dpi"]
        );
        assert!(report["displays"].is_array());
    } else if cfg!(target_os = "macos") {
        assert!(!report["displays"].as_array().unwrap().is_empty());
    }
    // On Linux, there may be no X server to ask.
}

#[test]
fn unknown_command_fails_with_usage_error() {
    let out = Command::new(env!("CARGO_BIN_EXE_br"))
        .arg("frobnicate")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}
