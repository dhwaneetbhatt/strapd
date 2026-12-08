//! Round-trip, streaming and state properties for reversible redaction.
//!
//! Case count defaults to 4096; override with `PROPTEST_CASES` (for example
//! `PROPTEST_CASES=100000 cargo test -p strapd-core --test sanitize_tokenization`).

use proptest::prelude::*;
use strapd_core::sanitize::{
    self, Categories, pii,
    tokenization::{
        Escape, Restorer, Selection, Vault, VaultView, detokenize, detokenize_chunk, tokenize,
    },
};

const NAMES: [&str; 14] = [
    "API_KEY",
    "AUTH",
    "COOKIE",
    "DATABASE",
    "CRYPTO_KEY",
    "PASSWORD",
    "TOKEN",
    "SIGNED_URL",
    "IP_ADDRESS",
    "EMAIL",
    "PHONE_NUMBER",
    "PAYMENT_CARD",
    "AADHAAR",
    "PAN",
];

fn config() -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(4096);
    ProptestConfig {
        cases,
        max_global_rejects: 1_000_000,
        ..ProptestConfig::default()
    }
}

fn alnum(len: std::ops::RangeInclusive<usize>) -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop::sample::select(
            b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ0123456789".to_vec(),
        ),
        len,
    )
    .prop_map(|bytes| String::from_utf8(bytes).unwrap())
}

/// Secrets, PII, literal and malformed tokens, markdown and Unicode noise.
fn fragment() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => "[ -~]{0,12}",
        2 => "\\PC{0,6}",
        2 => prop::sample::select(vec![" ", "\n", "\r\n", "\t", "\"", "'", "=", ":", ",", "{", "}", "\\"]).prop_map(str::to_owned),
        2 => prop::sample::select(vec![
            "[", "]", "[x]", "[TODO]", "[link](https://x.y)", "[EMAIL", "[EMAIL_", "[EMAIL_0]",
            "[EMAIL_01]", "[PAN_", "[PASSWORD_99999999999]", "[[", "[REDACTED_EMAIL]",
            "[REDACTED_PASSWORD]", "[API_KEY_", "[PHONE_NUMBER_4294967295]", "[AUTH_1",
        ]).prop_map(str::to_owned),
        2 => (prop::sample::select(NAMES.to_vec()), 1u32..6).prop_map(|(n, o)| format!("[{n}_{o}]")),
        2 => alnum(4..=20).prop_map(|v| format!("password={v}\n")),
        1 => alnum(4..=20).prop_map(|v| format!("DB_PASSWORD=\"{v}\"\n")),
        1 => alnum(4..=20).prop_map(|v| format!("\"password\":\"{v}\\\"x\"")),
        1 => alnum(4..=20).prop_map(|v| format!("spring.datasource.password: {v}\n")),
        1 => alnum(20..=40).prop_map(|v| format!("Authorization: Bearer {v}\n")),
        1 => alnum(20..=30).prop_map(|v| format!("api_key={v}\n")),
        1 => alnum(36..=36).prop_map(|v| format!("ghp_{v} ")),
        1 => alnum(40..=48).prop_map(|v| format!("sk-proj-{v} ")),
        1 => (alnum(3..=8), alnum(6..=12)).prop_map(|(u, p)| format!("postgres://{u}:{p}@db.internal:5432/app ")),
        1 => alnum(16..=32).prop_map(|v| format!("https://b.s3.amazonaws.com/k?X-Amz-Credential=AKIA/x&X-Amz-Signature={v} ")),
        1 => alnum(40..=64).prop_map(|v| format!("-----BEGIN PRIVATE KEY-----\n{v}\n-----END PRIVATE KEY-----\n")),
        1 => alnum(10..=20).prop_map(|v| format!("{{\"kty\":\"RSA\",\"n\":\"abc\",\"d\":\"{v}\"}}")),
        1 => alnum(8..=16).prop_map(|v| format!("Cookie: session={v}; theme=dark\n")),
        2 => (alnum(1..=8), prop::sample::select(vec!["example.com", "Example.COM", "corp.io"])).prop_map(|(u, d)| format!("{}@{d} ", u.to_lowercase())),
        1 => (0u8..=255, 0u8..=255).prop_map(|(a, b)| format!("10.{a}.{b}.7 ")),
        1 => Just("+91 98765 43210 ".to_owned()),
        1 => Just("4111 1111 1111 1111 ".to_owned()),
        1 => Just("ABCPD1234E ".to_owned()),
    ]
}

fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(fragment(), 0..24).prop_map(|parts| parts.concat())
}

/// Fragments separated by whitespace. Adjacent concatenation exposes a
/// pre-existing detector idempotence bug (see design: Risks). Escaped quotes
/// inside values are excluded for the same known bug.
fn separated_text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        fragment().prop_filter("known quote-parity bug", |f| !f.contains("\\\"")),
        0..24,
    )
    .prop_map(|parts| parts.join(" "))
}

fn selection() -> impl Strategy<Value = Selection> {
    (any::<u8>(), 0u8..64).prop_map(|(s, p)| Selection {
        secrets: Categories::from_bits(s),
        pii: pii::Categories::from_bits(p),
    })
}

/// Split `text` at char boundaries chosen by `cuts`.
fn chunks(text: &str, cuts: &[usize]) -> Vec<String> {
    let mut points: Vec<usize> = cuts
        .iter()
        .map(|cut| cut % (text.len() + 1))
        .filter(|&cut| text.is_char_boundary(cut))
        .collect();
    points.sort_unstable();
    points.dedup();
    let mut start = 0;
    let mut out = Vec::new();
    for point in points.into_iter().chain([text.len()]) {
        out.push(text[start..point].to_owned());
        start = point;
    }
    out
}

fn stream(
    text: &str,
    cuts: &[usize],
    vault: &VaultView<'_>,
    selection: Selection,
    escape: Escape,
) -> String {
    let mut restorer = Restorer::new(selection, escape);
    let mut output = String::new();
    for chunk in chunks(text, cuts) {
        restorer.push(vault, &chunk, &mut output);
    }
    restorer.finish(&mut output);
    output
}

fn stateless(
    text: &str,
    cuts: &[usize],
    vault: &VaultView<'_>,
    selection: Selection,
    escape: Escape,
) -> String {
    let mut carry = String::new();
    let mut output = String::new();
    for chunk in chunks(text, cuts) {
        let (emitted, next) = detokenize_chunk(&carry, &chunk, vault, selection, escape);
        output.push_str(&emitted);
        carry = next;
        assert!(carry.len() < 25, "carry exceeded one token prefix");
    }
    output + &carry
}

fn json_inner(text: &str) -> String {
    let quoted = serde_json::to_string(text).unwrap();
    quoted[1..quoted.len() - 1].to_owned()
}

fn hex(text: &str) -> Vec<u8> {
    let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    digits
        .as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

proptest! {
    #![proptest_config(config())]

    /// P1: restore(tokenize(x, v), v) == x for a fresh vault and any selection.
    #[test]
    fn p1_round_trip_with_fresh_vault(x in text(), selection in selection()) {
        let mut vault = Vault::default();
        let redacted = tokenize(&x, selection, &mut vault).unwrap().into_owned();
        let bytes = vault.to_bytes().unwrap();
        let view = VaultView::new(&bytes).unwrap();
        let restored = detokenize(&redacted, &view, Selection::ALL, Escape::None);
        prop_assert_eq!(restored.as_ref(), x.as_str());
    }

    /// P2: round trip across turns, for x where restoring x itself changes nothing.
    #[test]
    fn p2_round_trip_with_prior_vault(history in prop::collection::vec(text(), 1..4), x in text()) {
        let mut vault = Vault::default();
        for turn in &history {
            tokenize(turn, Selection::ALL, &mut vault).unwrap();
        }
        {
            let bytes = vault.to_bytes().unwrap();
            let view = VaultView::new(&bytes).unwrap();
            prop_assume!(detokenize(&x, &view, Selection::ALL, Escape::None).as_ref() == x.as_str());
        }
        let redacted = tokenize(&x, Selection::ALL, &mut vault).unwrap().into_owned();
        let bytes = vault.to_bytes().unwrap();
        let view = VaultView::new(&bytes).unwrap();
        let restored = detokenize(&redacted, &view, Selection::ALL, Escape::None);
        prop_assert_eq!(restored.as_ref(), x.as_str());
    }

    /// P3: any chunking, stateful or stateless, equals whole-text restoration.
    #[test]
    fn p3_streaming_is_chunking_invariant(
        x in text(),
        cuts in prop::collection::vec(any::<usize>(), 0..40),
        restore in selection(),
        json in any::<bool>(),
    ) {
        let mut vault = Vault::default();
        let redacted = tokenize(&x, Selection::ALL, &mut vault).unwrap().into_owned();
        let bytes = vault.to_bytes().unwrap();
        let view = VaultView::new(&bytes).unwrap();
        let escape = if json { Escape::Json } else { Escape::None };
        let whole = detokenize(&redacted, &view, restore, escape).into_owned();
        prop_assert_eq!(&stream(&redacted, &cuts, &view, restore, escape), &whole);
        prop_assert_eq!(&stateless(&redacted, &cuts, &view, restore, escape), &whole);
    }

    /// P4: byte-at-a-time streaming of arbitrary text equals whole restoration.
    #[test]
    fn p4_byte_streaming_matches_whole_on_arbitrary_text(x in text()) {
        let mut vault = Vault::default();
        tokenize(&x, Selection::ALL, &mut vault).unwrap();
        let bytes = vault.to_bytes().unwrap();
        let view = VaultView::new(&bytes).unwrap();
        let cuts: Vec<usize> = (0..=x.len()).collect();
        let whole = detokenize(&x, &view, Selection::ALL, Escape::None).into_owned();
        prop_assert_eq!(stream(&x, &cuts, &view, Selection::ALL, Escape::None), whole);
    }

    /// P5: restoring into a JSON string escapes values exactly once.
    #[test]
    fn p5_json_restoration_equals_escaping_the_original(x in text()) {
        let mut vault = Vault::default();
        let redacted = tokenize(&x, Selection::ALL, &mut vault).unwrap().into_owned();
        let bytes = vault.to_bytes().unwrap();
        let view = VaultView::new(&bytes).unwrap();
        prop_assert_eq!(
            detokenize(&json_inner(&redacted), &view, Selection::ALL, Escape::Json).into_owned(),
            json_inner(&x)
        );
    }

    /// P6: the same input and prefilled state yield identical text and serialized vaults.
    #[test]
    fn p6_prefilled_tokenization_is_deterministic(
        history in prop::collection::vec(text(), 1..5),
        message in text(),
    ) {
        let mut vault = Vault::default();
        for turn in &history {
            tokenize(turn, Selection::ALL, &mut vault).unwrap();
        }
        let mut reloaded = Vault::from_bytes(&vault.to_bytes().unwrap()).unwrap();
        let expected = tokenize(&message, Selection::ALL, &mut vault).unwrap();
        prop_assert_eq!(tokenize(&message, Selection::ALL, &mut reloaded).unwrap(), expected);
        prop_assert_eq!(vault, reloaded);
    }

    #[test]
    fn p13_new_and_previously_known_values_round_trip(
        value in alnum(8..=24).prop_filter("ordinary password", |s| s.bytes().any(|b| b.is_ascii_alphabetic())),
    ) {
        // Generated passwords can also match independent PII detectors.
        let selection = Selection {
            secrets: Categories::only(sanitize::Category::Passwords),
            pii: pii::Categories::NONE,
        };
        let mut vault = Vault::default();
        let initial = format!("password={value}\nrepeat ({value})");
        prop_assert_eq!(tokenize(&initial, selection, &mut vault).unwrap(),
            "password=[PASSWORD_1]\nrepeat ([PASSWORD_1])");

        let later = format!("after compaction: {value}; leave {value}é and 9{value}");
        let rendered = tokenize(&later, selection, &mut vault).unwrap();
        prop_assert_eq!(rendered.as_ref(), later.replacen(&value, "[PASSWORD_1]", 1));
        let bytes = vault.to_bytes().unwrap();
        let view = VaultView::new(&bytes).unwrap();
        prop_assert_eq!(detokenize(&rendered, &view, selection, Escape::None), later.as_str());
    }

    /// P7: re-deriving a vault from the same history is deterministic.
    #[test]
    fn p7_derived_vaults_are_deterministic(history in prop::collection::vec(text(), 1..5)) {
        let derive = || {
            let mut vault = Vault::default();
            let out: Vec<String> = history.iter().map(|m| tokenize(m, Selection::ALL, &mut vault).unwrap().into_owned()).collect();
            (out, vault)
        };
        prop_assert_eq!(derive(), derive());
    }

    /// P8: state serialization round trips.
    #[test]
    fn p8_vault_state_round_trips(history in prop::collection::vec(text(), 0..4)) {
        let mut vault = Vault::default();
        for message in &history {
            tokenize(message, Selection::ALL, &mut vault).unwrap();
        }
        let bytes = vault.to_bytes().unwrap();
        prop_assert!(VaultView::new(&bytes).is_ok());
        prop_assert_eq!(Vault::from_bytes(&bytes).unwrap(), vault);
        prop_assert_eq!(Vault::from_bytes(&[]).unwrap(), Vault::default());
    }

    /// P9: arbitrary or magic-prefixed bytes never panic state loading or restoration.
    #[test]
    fn p9_arbitrary_state_never_panics(
        mut bytes in prop::collection::vec(any::<u8>(), 0..400),
        magic in any::<bool>(),
    ) {
        if magic && bytes.len() >= 4 {
            bytes[..4].copy_from_slice(b"SVT\x01");
        }
        let _ = Vault::from_bytes(&bytes);
        if let Ok(view) = VaultView::new(&bytes) {
            let _ = detokenize("[EMAIL_1] [PHONE_NUMBER_4294967295] [PASSWORD_2] x", &view, Selection::ALL, Escape::None);
            let mut restorer = Restorer::new(Selection::ALL, Escape::Json);
            let mut output = String::new();
            restorer.push(&view, "[API_KEY_9][TOKEN_1", &mut output);
            restorer.finish(&mut output);
        }
    }

    /// P10: a chunk with an empty carry and no `[` passes through unchanged.
    #[test]
    fn p10_bracket_free_deltas_pass_through(chunk in "[^\\[]{0,64}") {
        let vault = Vault::default();
        let bytes = vault.to_bytes().unwrap();
        let view = VaultView::new(&bytes).unwrap();
        prop_assert_eq!(detokenize_chunk("", &chunk, &view, Selection::ALL, Escape::Json), (chunk.clone(), String::new()));
    }

    /// P11: idempotence. Ignored until detector context stability is fixed.
    #[test]
    #[ignore = "needs detector context stability; see GitHub issue for the pre-existing detector bug"]
    fn p11_tokenization_is_idempotent(x in separated_text(), selection in selection()) {
        let mut vault = Vault::default();
        let once = tokenize(&x, selection, &mut vault).unwrap().into_owned();
        let before = vault.clone();
        let twice = tokenize(&once, selection, &mut vault).unwrap().into_owned();
        prop_assert_eq!(twice, once);
        prop_assert_eq!(vault, before);
    }

    /// P12: no detectable residue. Ignored until detector context stability is fixed.
    #[test]
    #[ignore = "needs detector context stability; see GitHub issue for the pre-existing detector bug"]
    fn p12_tokenized_output_has_no_detectable_values(x in separated_text()) {
        let mut vault = Vault::default();
        let redacted = tokenize(&x, Selection::ALL, &mut vault).unwrap().into_owned();
        prop_assert_eq!(sanitize::secrets(&redacted, Categories::ALL).into_owned(), redacted.clone());
        prop_assert!(pii::detect(&redacted, pii::Categories::ALL).is_empty());
    }
}

#[test]
fn golden_state_two_passwords() {
    let mut vault = Vault::default();
    tokenize(
        "password=Secret1\npassword=Secret2\n",
        Selection::ALL,
        &mut vault,
    )
    .unwrap();
    let expected = hex(concat!(
        "53 56 54 01 ",
        "00000000 00000000 00000000 00000000 00000000 02000000 00000000 00000000 ",
        "00000000 00000000 00000000 00000000 00000000 00000000 ",
        "00000000 ",
        "00000000 00000000 00000000 00000000 00000000 0e000000 0e000000 0e000000 ",
        "0e000000 0e000000 0e000000 0e000000 0e000000 0e000000 ",
        "07000000 0e000000 ",
        "53 65 63 72 65 74 31 53 65 63 72 65 74 32"
    ));
    assert_eq!(vault.to_bytes().unwrap(), expected);
    assert_eq!(Vault::from_bytes(&expected).unwrap(), vault);

    let view = VaultView::new(&expected).unwrap();
    assert_eq!(
        detokenize(
            "[PASSWORD_1] [PASSWORD_2]",
            &view,
            Selection::ALL,
            Escape::None
        )
        .as_ref(),
        "Secret1 Secret2"
    );
}

#[test]
fn golden_state_hole_from_literal_token() {
    let mut vault = Vault::default();
    let output = tokenize("[EMAIL_1] bob@example.com", Selection::ALL, &mut vault)
        .unwrap()
        .into_owned();
    assert_eq!(output, "[EMAIL_1] [EMAIL_2]");

    let expected = hex(concat!(
        "53 56 54 01 ",
        "00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000 ",
        "02000000 ",
        "00000000 00000000 00000000 00000000 ",
        "00000000 ",
        "00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000 ",
        "0f000000 0f000000 0f000000 0f000000 0f000000 ",
        "00000000 0f000000 ",
        "62 6f 62 40 65 78 61 6d 70 6c 65 2e 63 6f 6d"
    ));
    assert_eq!(vault.to_bytes().unwrap(), expected);
    assert_eq!(Vault::from_bytes(&expected).unwrap(), vault);

    let view = VaultView::new(&expected).unwrap();
    assert_eq!(
        detokenize(&output, &view, Selection::ALL, Escape::None).as_ref(),
        "[EMAIL_1] bob@example.com"
    );
}

#[test]
fn golden_state_reserves_literal_beyond_issued_count() {
    let mut vault = Vault::default();
    let output = tokenize("[EMAIL_5]", Selection::ALL, &mut vault)
        .unwrap()
        .into_owned();
    assert_eq!(output, "[EMAIL_5]");

    let expected = hex(concat!(
        "53 56 54 01 ",
        "00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000 ",
        "00000000 00000000 00000000 00000000 00000000 ",
        "01000000 ",
        "09 05000000 ",
        "00000000 00000000 00000000 00000000 00000000 00000000 00000000 ",
        "00000000 00000000 00000000 00000000 00000000 00000000 00000000"
    ));
    assert_eq!(vault.to_bytes().unwrap(), expected);
    assert_eq!(Vault::from_bytes(&expected).unwrap(), vault);
}

#[test]
fn empty_state_reads_as_an_empty_vault() {
    assert_eq!(Vault::from_bytes(&[]).unwrap(), Vault::default());
    let view = VaultView::new(&[]).unwrap();
    assert_eq!(
        detokenize("[EMAIL_1] plain", &view, Selection::ALL, Escape::None).as_ref(),
        "[EMAIL_1] plain"
    );
    assert_eq!(
        detokenize_chunk("", "plain", &view, Selection::ALL, Escape::Json),
        ("plain".to_owned(), String::new())
    );
}

#[test]
fn invalid_state_is_rejected_without_echoing_values() {
    for bytes in [
        b"SVT\x01".to_vec(),
        b"SVT\x02\x00\x00\x00\x00".to_vec(),
        vec![0xFF; 80],
    ] {
        let error = Vault::from_bytes(&bytes).unwrap_err();
        assert_eq!(error, "Vault state is invalid");
    }
}

#[test]
fn overlapping_secret_is_withheld_from_email_only_restoration() {
    let original = "password=Alpha&beta@example.com";
    let mut vault = Vault::default();
    let output = tokenize(original, Selection::ALL, &mut vault).unwrap();
    assert_eq!(output, "password=[PASSWORD_1]");
    let bytes = vault.to_bytes().unwrap();
    let view = VaultView::new(&bytes).unwrap();
    let email_only = Selection {
        secrets: Categories::NONE,
        pii: pii::Categories::ALL,
    };
    assert_eq!(detokenize(&output, &view, email_only, Escape::None), output);
    assert_eq!(
        detokenize(&output, &view, Selection::ALL, Escape::None),
        original
    );
}

#[test]
fn corrupt_offsets_cannot_cross_category_boundaries() {
    let mut vault = Vault::default();
    tokenize(
        "password=abc\npassword=def\nbob@example.com",
        Selection::ALL,
        &mut vault,
    )
    .unwrap();
    let mut bytes = vault.to_bytes().unwrap();
    // Rewind the last password offset into the first password.
    bytes[124..128].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(
        VaultView::new(&bytes).err().as_deref(),
        Some("Vault state is invalid")
    );
    assert_eq!(
        Vault::from_bytes(&bytes).unwrap_err(),
        "Vault state is invalid"
    );
}

#[test]
fn overlapping_known_values_respect_boundaries_and_categories() {
    let mut vault = Vault::default();
    tokenize(
        "password=FixturePass418\npassword=prefix-FixturePass418\nfixture@example.com",
        Selection::ALL,
        &mut vault,
    )
    .unwrap();

    let selection = Selection {
        secrets: Categories::ALL,
        pii: pii::Categories::NONE,
    };
    let later = "xprefix-FixturePass418 fixture@example.com";
    assert_eq!(
        tokenize(later, selection, &mut vault).unwrap(),
        "xprefix-[PASSWORD_1] fixture@example.com"
    );
}

#[test]
fn known_value_matches_after_repeated_punctuation_prefixes() {
    let mut vault = Vault::default();
    let value = format!("{}stop", ".".repeat(8_192));
    assert_eq!(
        tokenize(&format!("password='{value}'"), Selection::ALL, &mut vault).unwrap(),
        "password='[PASSWORD_1]'"
    );
    let near_match = format!("{}go", ".".repeat(32_768));
    let input = format!("{near_match} ({value})");
    assert_eq!(
        tokenize(&input, Selection::ALL, &mut vault).unwrap(),
        format!("{near_match} ([PASSWORD_1])")
    );
}

#[test]
fn known_value_spans_never_rewrite_token_syntax() {
    let mut vault = Vault::default();
    tokenize("password=PASSWORD_99", Selection::ALL, &mut vault).unwrap();
    let output = tokenize(
        "[PASSWORD_99] PASSWORD_99 [PASSWORD_1]",
        Selection::ALL,
        &mut vault,
    )
    .unwrap();
    assert_eq!(output, "[PASSWORD_99] [PASSWORD_1] [PASSWORD_1]");
    assert_eq!(
        tokenize("password=fixture1\nfixture1", Selection::ALL, &mut vault).unwrap(),
        "password=[PASSWORD_2]\n[PASSWORD_2]"
    );
}

#[test]
fn short_vault_values_require_detection_context() {
    let mut vault = Vault::default();
    tokenize("password=short7", Selection::ALL, &mut vault).unwrap();
    assert_eq!(
        tokenize("bare short7", Selection::ALL, &mut vault).unwrap(),
        "bare short7"
    );
}

#[test]
fn repeats_of_expanded_matches_are_tokenized_in_the_first_call() {
    let mut vault = Vault::default();
    tokenize("password=\"a7;tail99\"", Selection::ALL, &mut vault).unwrap();
    let text = "password=x-a7;tail99\nrepeat x-a7;tail99";
    let first = tokenize(text, Selection::ALL, &mut vault).unwrap();
    assert_eq!(first, "password=[PASSWORD_2]\nrepeat [PASSWORD_2]");
    assert_eq!(tokenize(text, Selection::ALL, &mut vault).unwrap(), first);
}

#[test]
fn detectors_protect_text_around_literal_tokens() {
    let mut vault = Vault::default();
    assert_eq!(
        tokenize(
            "password=\"FixturePass418[EMAIL_99]tail\"",
            Selection::ALL,
            &mut vault
        )
        .unwrap(),
        "password=\"[PASSWORD_1][EMAIL_99][PASSWORD_2]\""
    );
}

#[test]
fn earlier_known_secret_wins_over_later_detected_secret_within_pii() {
    let mut vault = Vault::default();
    tokenize("password=KnownPass418", Selection::ALL, &mut vault).unwrap();
    let value = "foo+KnownPass418+sk_test_0123456789abcdef@example.com";
    assert_eq!(
        tokenize(value, Selection::ALL, &mut vault).unwrap(),
        "[PASSWORD_2]"
    );
}

#[test]
fn known_overlap_does_not_hide_standalone_detected_values() {
    let mut vault = Vault::default();
    tokenize("password=\"a7;tail99\"", Selection::ALL, &mut vault).unwrap();
    let text = "password=lead99-a7;tail99\nrepeat lead99-a7";
    assert_eq!(
        tokenize(text, Selection::ALL, &mut vault).unwrap(),
        "password=[PASSWORD_2]\nrepeat [PASSWORD_3]"
    );
}
