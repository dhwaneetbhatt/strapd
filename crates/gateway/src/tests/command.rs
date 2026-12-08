use std::{ffi::OsString, fs, os::unix::fs::PermissionsExt};

use super::*;

#[test]
fn rejects_codex_routing_overrides() {
    for flag in [
        "-c",
        "-cmodel_provider=openai",
        "--config=model_provider=openai",
        "-pother",
        "--profile=other",
        "--ignore-user-config",
        "--remote=ws://example.test",
        "--oss",
        "--local-provider",
        "--cloud",
        "--enable=tui_multi_backend",
    ] {
        let args = ["exec", flag].map(OsString::from);
        assert!(validate_codex_args(&args).is_err(), "{flag}");
    }
    let args = ["exec", "-m", "example", "--", "--profile"].map(OsString::from);
    assert!(validate_codex_args(&args).is_ok());
    let args = ["exec", "--enable", "enable_request_compression"].map(OsString::from);
    assert!(validate_codex_args(&args).is_err());
    let args = ["--model", "cloud", "cloud"].map(OsString::from);
    assert!(validate_codex_args(&args).is_err());
    let args = ["--image=fixture.png", "cloud"].map(OsString::from);
    assert!(validate_codex_args(&args).is_err());
    let args = ["ordinary-prompt", "cloud"].map(OsString::from);
    assert!(validate_codex_args(&args).is_err());
    let args = ["--image", "fixture.png", "--sandbox", "read-only", "cloud"].map(OsString::from);
    assert!(validate_codex_args(&args).is_err());
}

#[test]
fn codex_routing_words_are_valid_prompts_and_option_values() {
    for args in [
        &["exec", "cloud"][..],
        &["exec", "resume", "fixture-thread", "app-server"],
        &["--model", "cloud", "exec", "queue"],
        &["--model", "cloud", "hello"],
        &["--image", "fixture.png", "cloud"],
        &["--", "cloud"],
    ] {
        let args = args.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(validate_codex_args(&args).is_ok(), "{args:?}");
    }
}

#[test]
fn codex_policy_must_leave_routing_to_the_gateway() {
    for requirements in [
        r#"{"modelProvider":"openai"}"#,
        r#"{"modelProviders":{"strapd":{"base_url":"https://example.test"}}}"#,
        r#"{"featureRequirements":{"tui_multi_backend":true}}"#,
    ] {
        let output = format!(r#"{{"configRequirements":{{"requirements":{requirements}}}}}"#);
        assert_eq!(
            validate_codex_policy(output.as_bytes()),
            Err("managed Codex policy conflicts with gateway routing")
        );
    }
    assert!(validate_codex_policy(br#"{"configRequirements":{"requirements":null}}"#).is_ok());
    assert!(
        validate_codex_policy(
            br#"{"configRequirements":{"requirements":{"allowedSandboxModes":["read-only"]}}}"#
        )
        .is_ok()
    );
    assert!(validate_codex_policy(b"{}").is_err());
}

#[test]
fn codex_profile_is_private_and_keeps_the_url_out_of_arguments() {
    let home = tempfile::tempdir().unwrap();
    let mut child = Command::new("codex");
    let base = "http://127.0.0.1:41234/mock-secret-path";
    let file = codex_profile(&mut child, home.path(), base, CodexAuth::SavedApiKey).unwrap();
    let args: Vec<_> = child.as_std().get_args().collect();
    assert_eq!(args[0], "--profile");
    assert!(args.iter().all(|arg| !arg.to_string_lossy().contains(base)));
    assert_eq!(file.path().parent(), Some(home.path()));
    assert_eq!(
        file.as_file().metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    let contents = fs::read_to_string(file.path()).unwrap();
    assert!(contents.contains(&format!("base_url = \"{base}\"")));
    assert!(contents.contains("requires_openai_auth = true"));
    assert!(!contents.contains("env_key"));
    let path = file.path().to_owned();
    drop(file);
    assert!(!path.exists());
}

#[test]
fn parses_codex_login_modes_and_excludes_loopback_from_proxies() {
    assert_eq!(
        CodexAuth::from_status(b"warning\nAPI key configured - skimmed\nnotice\n"),
        Some(CodexAuth::SavedApiKey)
    );
    assert_eq!(
        CodexAuth::from_status(b"Logged in using ChatGPT\n"),
        Some(CodexAuth::ChatGpt)
    );
    assert_eq!(CodexAuth::from_status(b"Not logged in\n"), None);
    let mut child = Command::new("claude");
    exclude_loopback(&mut child, "NO_PROXY", Some("example.test".into()));
    exclude_loopback(&mut child, "no_proxy", None);
    let env: std::collections::HashMap<_, _> = child.as_std().get_envs().collect();
    assert_eq!(
        env[std::ffi::OsStr::new("NO_PROXY")].unwrap(),
        "example.test,127.0.0.1"
    );
    assert_eq!(env[std::ffi::OsStr::new("no_proxy")].unwrap(), "127.0.0.1");
}
