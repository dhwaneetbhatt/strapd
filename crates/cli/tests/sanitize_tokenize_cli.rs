mod common;

use common::{assert_failure_contains, assert_success, strapd};
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

/// A fresh directory per test; the process id keeps concurrent runs apart.
fn directory(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("strapd-tokenize-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir(&path).unwrap();
    path
}

fn vault(directory: &std::path::Path) -> String {
    directory.join("vault.bin").to_str().unwrap().to_owned()
}

#[test]
fn tokenize_then_detokenize_round_trips_a_properties_file_byte_exactly() {
    let dir = directory("round-trip");
    let vault = vault(&dir);
    let input = "spring.datasource.url=jdbc:postgresql://app:Sup3rS3cret@db.internal:5432/app\r\n\
                 spring.datasource.password=Sup3rS3cret\r\n\
                 admin.email=alice@example.com\r\n\
                 host=10.20.30.40\r\n\
                 \r\n";
    let tokenized = strapd(
        &["sanitize", "all", "--tokenize", "--vault", &vault],
        Some(input.as_bytes()),
    );
    assert!(
        tokenized.output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&tokenized.output.stderr)
    );
    assert!(tokenized.output.stderr.is_empty());
    let trailing = |bytes: &[u8]| {
        bytes
            .iter()
            .rev()
            .take_while(|byte| matches!(byte, b'\n' | b'\r'))
            .count()
    };
    assert_eq!(
        trailing(&tokenized.output.stdout),
        trailing(input.as_bytes()),
        "tokenize changed the trailing newlines"
    );
    let text = String::from_utf8(tokenized.output.stdout.clone()).unwrap();
    assert!(text.contains("[PASSWORD_1]"), "unexpected output: {text}");
    assert!(text.contains("[EMAIL_1]"), "unexpected output: {text}");
    assert!(!text.contains("Sup3rS3cret"));

    let restored = strapd(
        &["sanitize", "all", "--detokenize", "--vault", &vault],
        Some(&tokenized.output.stdout),
    );
    assert_success(&restored, input.as_bytes());

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn tokenize_appends_new_values_to_an_existing_vault() {
    let dir = directory("append");
    let vault = vault(&dir);
    let first = strapd(
        &[
            "sanitize",
            "secrets",
            "--tokenize",
            "--vault",
            &vault,
            "password=Alpha1",
        ],
        None,
    );
    assert_success(&first, b"password=[PASSWORD_1]");
    let second = strapd(
        &[
            "sanitize",
            "secrets",
            "--tokenize",
            "--vault",
            &vault,
            "password=Beta2",
        ],
        None,
    );
    assert_success(&second, b"password=[PASSWORD_2]");
    let repeat = strapd(
        &[
            "sanitize",
            "all",
            "--tokenize",
            "--vault",
            &vault,
            "password=Alpha1",
        ],
        None,
    );
    assert_success(&repeat, b"password=[PASSWORD_1]");

    let restored = strapd(
        &["sanitize", "secrets", "--detokenize", "--vault", &vault],
        Some(b"[PASSWORD_1] [PASSWORD_2]"),
    );
    assert_success(&restored, b"Alpha1 Beta2");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn category_flags_limit_what_is_tokenized_and_all_conflicts_with_them() {
    let dir = directory("categories");
    let vault = vault(&dir);
    let input = "password=Alpha1 admin=alice@example.com";
    let result = strapd(
        &[
            "sanitize",
            "secrets",
            "--tokenize",
            "--vault",
            &vault,
            "--passwords",
            input,
        ],
        None,
    );
    assert_success(&result, b"password=[PASSWORD_1] admin=alice@example.com");

    let conflict = strapd(
        &[
            "sanitize",
            "pii",
            "--tokenize",
            "--vault",
            &vault,
            "--all",
            "--emails",
            input,
        ],
        None,
    );
    assert_failure_contains(&conflict, "cannot be used with");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn detokenize_restores_only_selected_categories() {
    let dir = directory("selected");
    let vault = vault(&dir);
    let tokenized = strapd(
        &[
            "sanitize",
            "all",
            "--tokenize",
            "--vault",
            &vault,
            "password=Alpha1 alice@example.com",
        ],
        None,
    );
    assert!(
        tokenized.output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&tokenized.output.stderr)
    );
    let restored = strapd(
        &[
            "sanitize",
            "secrets",
            "--detokenize",
            "--vault",
            &vault,
            "--passwords",
            "[PASSWORD_1] [EMAIL_1]",
        ],
        None,
    );
    assert_success(&restored, b"Alpha1 [EMAIL_1]");
    let pii = strapd(
        &[
            "sanitize",
            "pii",
            "--detokenize",
            "--vault",
            &vault,
            "[PASSWORD_1] [EMAIL_1]",
        ],
        None,
    );
    assert_success(&pii, b"[PASSWORD_1] alice@example.com");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn detokenize_streams_a_token_split_across_a_slow_pipe() {
    let dir = directory("delayed-pipe");
    let vault = vault(&dir);
    let mut child = Command::new(env!("CARGO_BIN_EXE_strapd"))
        .args(["sanitize", "secrets", "--detokenize", "--vault", &vault])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to start strapd");
    // Detokenization must wait for input even when the vault does not yet exist.
    thread::sleep(Duration::from_millis(150));
    assert!(child.try_wait().unwrap().is_none());
    let tokenized = strapd(
        &[
            "sanitize",
            "secrets",
            "--tokenize",
            "--vault",
            &vault,
            "password=Sup3rS3cret",
        ],
        None,
    );
    assert_success(&tokenized, b"password=[PASSWORD_1]");

    let mut stdout = child.stdout.take().unwrap();
    let (send_prefix, receive_prefix) = mpsc::channel();
    let reader = thread::spawn(move || {
        let mut prefix = [0; 3];
        send_prefix
            .send(stdout.read_exact(&mut prefix).map(|()| prefix.to_vec()))
            .unwrap();
        let mut restored = [0; b"Sup3rS3cret ".len()];
        send_prefix
            .send(stdout.read_exact(&mut restored).map(|()| restored.to_vec()))
            .unwrap();
        let mut remainder = Vec::new();
        stdout.read_to_end(&mut remainder).unwrap();
        remainder
    });
    let prefix;
    let restored_ready;
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"ok [PASS").unwrap();
        prefix = receive_prefix.recv_timeout(Duration::from_secs(5));
        stdin.write_all(b"WORD_1] \xe2").unwrap();
        restored_ready = receive_prefix.recv_timeout(Duration::from_secs(5));
        stdin.write_all(b"\x98\x83").unwrap();
    }
    let output = child.wait_with_output().expect("failed to wait for strapd");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(prefix.unwrap().unwrap(), *b"ok ");
    assert_eq!(restored_ready.unwrap().unwrap(), b"Sup3rS3cret ");
    assert_eq!(reader.join().unwrap(), "☃".as_bytes());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn parse_errors_do_not_echo_extra_positional_text() {
    for (scope, mode) in [
        ("all", "--tokenize"),
        ("secrets", "--detokenize"),
        ("pii", "--tokenize"),
    ] {
        let result = strapd(
            &[
                "sanitize",
                scope,
                mode,
                "--vault",
                "unused",
                "first",
                "do-not-echo",
            ],
            None,
        );
        assert_failure_contains(&result, "Invalid argument");
        assert!(!String::from_utf8_lossy(&result.output.stderr).contains("do-not-echo"));
    }
}

#[test]
fn detokenize_escapes_restored_values_for_json_strings() {
    let dir = directory("escape");
    let vault = vault(&dir);
    let tokenized = strapd(
        &[
            "sanitize",
            "secrets",
            "--tokenize",
            "--vault",
            &vault,
            "password='a\"b'",
        ],
        None,
    );
    assert_success(&tokenized, b"password='[PASSWORD_1]'");

    let plain = strapd(
        &[
            "sanitize",
            "secrets",
            "--detokenize",
            "--vault",
            &vault,
            "[PASSWORD_1]",
        ],
        None,
    );
    assert_success(&plain, b"a\"b");
    let escaped = strapd(
        &[
            "sanitize",
            "secrets",
            "--detokenize",
            "--vault",
            &vault,
            "--escape",
            "json",
            "[PASSWORD_1]",
        ],
        None,
    );
    assert_success(&escaped, b"a\\\"b");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn detokenize_requires_an_existing_vault() {
    let dir = directory("missing");
    let missing = dir.join("absent.bin");
    let result = strapd(
        &[
            "sanitize",
            "all",
            "--detokenize",
            "--vault",
            missing.to_str().unwrap(),
            "x",
        ],
        None,
    );
    assert_failure_contains(&result, "Vault file not found");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn detokenize_rejects_invalid_utf8_on_stdin() {
    let dir = directory("invalid-utf8");
    let vault = vault(&dir);
    let tokenized = strapd(
        &[
            "sanitize",
            "all",
            "--tokenize",
            "--vault",
            &vault,
            "password=Alpha1",
        ],
        None,
    );
    assert_success(&tokenized, b"password=[PASSWORD_1]");
    let result = strapd(
        &["sanitize", "all", "--detokenize", "--vault", &vault],
        Some(&[0xFF, 0xFE]),
    );
    assert_failure_contains(&result, "Input is not valid UTF-8");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn invalid_vault_state_is_reported_without_echoing_values() {
    let dir = directory("invalid-state");
    let vault = vault(&dir);
    let created = strapd(
        &["sanitize", "all", "--tokenize", "--vault", &vault],
        Some(b"plain"),
    );
    assert_success(&created, b"plain");
    // Overwrite in place to retain the permissions that the CLI set on creation.
    fs::write(&vault, b"not a vault").unwrap();
    let result = strapd(
        &[
            "sanitize",
            "all",
            "--detokenize",
            "--vault",
            &vault,
            "password=Alpha1",
        ],
        None,
    );
    assert_failure_contains(&result, "Vault state is invalid");
    assert!(!String::from_utf8_lossy(&result.output.stderr).contains("Alpha1"));
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn vault_files_are_created_owner_only_and_unsafe_files_are_refused() {
    use std::os::unix::fs::PermissionsExt;

    let dir = directory("permissions");
    let vault = vault(&dir);
    let created = strapd(
        &[
            "sanitize",
            "all",
            "--tokenize",
            "--vault",
            &vault,
            "password=Alpha1",
        ],
        None,
    );
    assert_success(&created, b"password=[PASSWORD_1]");
    let mode = fs::metadata(&vault).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0, "vault mode was {:o}", mode & 0o777);

    fs::set_permissions(&vault, fs::Permissions::from_mode(0o644)).unwrap();
    let refused = strapd(
        &[
            "sanitize",
            "all",
            "--detokenize",
            "--vault",
            &vault,
            "[PASSWORD_1]",
        ],
        None,
    );
    assert_failure_contains(&refused, "chmod 600");
    let refused_tokenize = strapd(
        &[
            "sanitize",
            "all",
            "--tokenize",
            "--vault",
            &vault,
            "password=Beta2",
        ],
        None,
    );
    assert_failure_contains(&refused_tokenize, "chmod 600");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn help_lists_modes_and_only_the_scoped_category_flags() {
    for (scope, emails, passwords) in [
        ("all", false, false),
        ("pii", true, false),
        ("secrets", false, true),
    ] {
        let result = strapd(&["sanitize", scope, "--help"], None);
        assert!(result.output.status.success());
        let help = String::from_utf8_lossy(&result.output.stdout);
        for expected in ["--vault", "--tokenize", "--detokenize", "--escape"] {
            assert!(help.contains(expected), "help omitted {expected}: {help}");
        }
        assert_eq!(help.contains("--emails"), emails);
        assert_eq!(help.contains("--passwords"), passwords);
    }
}

#[cfg(windows)]
#[test]
fn windows_vault_does_not_inherit_shared_acl_and_refuses_explicit_grants() {
    fn grant_read(path: &std::path::Path, grant: &str) {
        let result = Command::new("icacls")
            .arg(path)
            .args(["/grant", grant])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "icacls failed: {} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }

    let dir = directory("windows-vault-acl");
    grant_read(&dir, "*S-1-1-0:(OI)(CI)R");
    let vault = vault(&dir);
    let tokenize = ["sanitize", "all", "--tokenize", "--vault", &vault];
    let restore = ["sanitize", "all", "--detokenize", "--vault", &vault];
    assert_success(
        &strapd(&tokenize, Some(b"password=alpha")),
        b"password=[PASSWORD_1]",
    );
    assert_success(
        &strapd(&tokenize, Some(b"password=beta")),
        b"password=[PASSWORD_2]",
    );
    assert_success(
        &strapd(&restore, Some(b"password=[PASSWORD_1]")),
        b"password=alpha",
    );

    grant_read(std::path::Path::new(&vault), "*S-1-1-0:R");
    let state = fs::read(&vault).unwrap();
    let refused = strapd(&tokenize, Some(b"password=gamma"));
    assert_failure_contains(&refused, "Vault file is not owner-only");
    assert!(refused.output.stdout.is_empty());
    let refused = strapd(&restore, Some(b"password=[PASSWORD_1]"));
    assert_failure_contains(&refused, "Vault file is not owner-only");
    assert!(refused.output.stdout.is_empty());
    assert_eq!(fs::read(&vault).unwrap(), state);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn all_masks_both_scopes_without_a_mode_flag() {
    assert_success(
        &strapd(
            &["sanitize", "all", "password=alpha owner=dev@example.com"],
            None,
        ),
        b"password=[REDACTED_PASSWORD] owner=[REDACTED_EMAIL]\n",
    );
    let overlap = format!("ghp_{}@example.com", "A".repeat(36));
    assert_success(
        &strapd(&["sanitize", "all", &overlap], None),
        b"[REDACTED_API_KEY]\n",
    );
}

#[test]
fn an_invalid_scope_does_not_echo_input() {
    for command in ["sanitize", "redact"] {
        let result = strapd(
            &[
                command,
                "password=sample",
                "--tokenize",
                "--vault",
                "unused",
            ],
            None,
        );
        assert_failure_contains(&result, "Expected all, pii, or secrets");
        assert!(!String::from_utf8_lossy(&result.output.stderr).contains("password=sample"));
    }
}

#[test]
fn pii_tokenization_leaves_secrets_alone() {
    let dir = directory("pii-only");
    let vault = vault(&dir);
    assert_success(
        &strapd(
            &[
                "sanitize",
                "pii",
                "--tokenize",
                "--vault",
                &vault,
                "password=alpha owner=dev@example.com",
            ],
            None,
        ),
        b"password=alpha owner=[EMAIL_1]",
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn mode_arguments_enforce_the_vault_and_reject_conflicting_options() {
    for scope in ["all", "secrets", "pii"] {
        for (options, problem) in [
            (&["--tokenize"][..], "--vault"),
            (&["--detokenize"][..], "--vault"),
            (&["--vault", "unused"][..], "--tokenize"),
            (
                &["--vault", "unused", "--tokenize", "--detokenize"][..],
                "cannot be used with",
            ),
            (
                &["--vault", "unused", "--tokenize", "--escape", "json"][..],
                "cannot be used with",
            ),
        ] {
            let mut args = vec!["sanitize", scope];
            args.extend_from_slice(options);
            assert_failure_contains(&strapd(&args, None), problem);
        }
    }
    assert_failure_contains(
        &strapd(
            &["sanitize", "pii", "-p", "--tokenize", "--vault", "unused"],
            None,
        ),
        "cannot be used with",
    );
    assert_failure_contains(
        &strapd(
            &[
                "sanitize",
                "all",
                "--tokenize",
                "--vault",
                "unused",
                "--emails",
            ],
            None,
        ),
        "Invalid argument",
    );
}
