use serde_json::{Value, json};
use strapd_core::string::diff;
use strapd_wasm_portable::{
    CharacterType, DiffHunk, DiffLine, DiffLineKind, Guest, Tools, ValueEscape,
};

#[test]
fn tokenization_adapter_round_trips_across_calls_and_selections() {
    let texts = vec![
        "password=Alpha1".to_owned(),
        "admin=alice@example.com".to_owned(),
    ];
    let first = Tools::tokenize(texts.clone(), Vec::new(), 255, 63).unwrap();
    assert_eq!(first.texts, ["password=[PASSWORD_1]", "admin=[EMAIL_1]"]);

    // The returned state carries assignments into later batches.
    let second = Tools::tokenize(
        vec!["host=10.20.30.40".to_owned()],
        first.state.clone(),
        255,
        63,
    )
    .unwrap();
    assert_eq!(second.texts, ["host=[IP_ADDRESS_1]"]);

    // Restoring with a selection leaves unselected tokens as written.
    let secrets_only = Tools::detokenize(
        String::new(),
        "password=[PASSWORD_1] admin=[EMAIL_1]".to_owned(),
        second.state.clone(),
        255,
        0,
        ValueEscape::None,
    )
    .unwrap();
    assert_eq!(secrets_only.text, "password=Alpha1 admin=[EMAIL_1]");
    assert!(secrets_only.carry.is_empty());

    let restored = Tools::detokenize(
        String::new(),
        "password=[PASSWORD_1] admin=[EMAIL_1] host=[IP_ADDRESS_1]".to_owned(),
        second.state,
        255,
        63,
        ValueEscape::None,
    )
    .unwrap();
    assert_eq!(
        restored.text,
        "password=Alpha1 admin=alice@example.com host=10.20.30.40"
    );
}

#[test]
fn detokenization_adapter_hands_back_a_partial_token() {
    let tokenized =
        Tools::tokenize(vec!["password=Alpha1".to_owned()], Vec::new(), 255, 63).unwrap();
    let first = Tools::detokenize(
        String::new(),
        "password=[PASS".to_owned(),
        tokenized.state.clone(),
        255,
        63,
        ValueEscape::None,
    )
    .unwrap();
    assert_eq!(first.text, "password=");
    assert_eq!(first.carry, "[PASS");

    let second = Tools::detokenize(
        first.carry,
        "WORD_1] ok".to_owned(),
        tokenized.state,
        255,
        63,
        ValueEscape::None,
    )
    .unwrap();
    assert_eq!(second.text, "Alpha1 ok");
    assert!(second.carry.is_empty());
}

#[test]
fn tokenization_adapter_escapes_json_and_current_tokens_only() {
    let tokenized =
        Tools::tokenize(vec!["password='a\"b'".to_owned()], Vec::new(), 255, 63).unwrap();
    assert_eq!(tokenized.texts, ["password='[PASSWORD_1]'"]);
    let restored = Tools::detokenize(
        String::new(),
        "[PASSWORD_1] [PASSWORD_2]".to_owned(),
        tokenized.state,
        255,
        63,
        ValueEscape::Json,
    )
    .unwrap();
    assert_eq!(restored.text, "a\\\"b [PASSWORD_2]");
}

#[test]
fn tokenization_adapter_rejects_invalid_state_and_recovers() {
    for state in [b"SVT\x02".to_vec(), vec![0xFF; 80]] {
        assert_eq!(
            Tools::tokenize(vec!["x".to_owned()], state.clone(), 255, 63).unwrap_err(),
            "Vault state is invalid"
        );
        assert_eq!(
            Tools::detokenize(
                String::new(),
                "[PASSWORD_1]".to_owned(),
                state,
                255,
                63,
                ValueEscape::None,
            )
            .unwrap_err(),
            "Vault state is invalid"
        );
    }
    let recovered =
        Tools::tokenize(vec!["password=Alpha1".to_owned()], Vec::new(), 255, 63).unwrap();
    assert_eq!(recovered.texts, ["password=[PASSWORD_1]"]);
}

#[test]
fn empty_state_reads_as_an_empty_vault() {
    let restored = Tools::detokenize(
        String::new(),
        "[PASSWORD_1] plain".to_owned(),
        Vec::new(),
        255,
        63,
        ValueEscape::None,
    )
    .unwrap();
    assert_eq!(restored.text, "[PASSWORD_1] plain");
    assert!(restored.carry.is_empty());

    let tokenized = Tools::tokenize(vec!["plain".to_owned()], Vec::new(), 255, 63).unwrap();
    assert_eq!(tokenized.texts, ["plain"]);
    assert_eq!(
        Tools::tokenize(vec![], Vec::new(), 255, 63).unwrap().texts,
        [""; 0]
    );
}

#[test]
fn generation_rejects_invalid_counts_and_ranges() {
    for count in [0, 1025, u32::MAX] {
        assert!(Tools::uuid_generate_v4(count).is_err());
        assert!(Tools::uuid_generate_v7(count).is_err());
        assert!(Tools::ulid_generate(count).is_err());
        assert!(Tools::random_number(1, 2, count).is_err());
        assert!(Tools::random_string(count, 8, vec![CharacterType::Lowercase], None).is_err());
    }
    assert!(Tools::random_number(2, 1, 1).is_err());
    assert_eq!(
        Tools::random_number(i64::MIN, i64::MIN, 1).unwrap(),
        [i64::MIN]
    );
    assert_eq!(
        Tools::random_number(i64::MAX, i64::MAX, 1).unwrap(),
        [i64::MAX]
    );
    assert_eq!(Tools::uuid_generate_v7(1024).unwrap().lines().count(), 1024);
}

#[test]
fn binary_and_sampling_adapters_preserve_core_results() {
    let bytes = vec![0, 255, 128, 10];
    assert_eq!(
        Tools::base64_decode(Tools::base64_encode(bytes.clone())).unwrap(),
        bytes
    );
    assert_eq!(
        Tools::hex_decode(Tools::hex_encode(bytes.clone())).unwrap(),
        bytes
    );
    let input = r#"[null, [], 1, 2, 3]"#;
    for seed in [0, 1 << 63, u64::MAX] {
        let expected = strapd_core::data_formats::json_sample::sample(input, 1, seed).unwrap();
        let actual = Tools::json_sample(input.into(), 1, seed).unwrap();
        assert_eq!(actual.output, expected.output);
        assert_eq!(actual.filtered_nulls, 1);
        assert_eq!(actual.filtered_empty_arrays, 1);
        assert_eq!(actual.omitted_total, 2);
        assert_eq!(actual.arrays[0].path, expected.sampling.arrays[0].path);
    }
}

#[test]
fn detection_adapter_uses_utf8_offsets_and_category_bits() {
    let input = "🙂 dev@example.com";
    let expected =
        strapd_core::sanitize::pii::detect(input, strapd_core::sanitize::pii::Categories::ALL);
    let actual = Tools::detect_pii(input.into(), 255);
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert_eq!(actual.category, expected.category as u8);
        assert_eq!(actual.start as usize, expected.range.start);
        assert_eq!(actual.end as usize, expected.range.end);
    }
    assert!(Tools::detect_pii(input.into(), 0).is_empty());
}

#[test]
fn diff_adapters_match_shared_fixture_and_core_unified_output() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/text-diff.json")).unwrap();
    let from = fixture["from"].as_str().unwrap();
    let to = fixture["to"].as_str().unwrap();
    let context = fixture["context"].as_u64().unwrap() as u32;
    let from_label = fixture["from-label"].as_str().unwrap();
    let to_label = fixture["to-label"].as_str().unwrap();
    let expected = diff::unified(
        &diff::diff(from, to, context as usize),
        from_label,
        to_label,
    );

    let actual = Tools::text_diff(from.into(), to.into(), context);
    assert_eq!(
        json!({
            "added": actual.added,
            "removed": actual.removed,
            "hunks": actual.hunks.into_iter().map(hunk_json).collect::<Vec<_>>(),
        }),
        fixture["structured"]
    );
    assert_eq!(expected, fixture["unified"].as_str().unwrap());
    assert_eq!(
        Tools::text_diff_unified(
            from.into(),
            to.into(),
            context,
            from_label.into(),
            to_label.into()
        ),
        expected
    );
}

#[test]
fn diff_segments_exclude_crlf_and_preserve_empty_lines() {
    let from = "\r\nlet timeout = 30\r\nkeep\r\n";
    let to = "\r\nlet timeout = 60\nkeep\r\n";
    let actual = Tools::text_diff(from.into(), to.into(), 3);
    let hunk = hunk_json(actual.hunks.into_iter().next().unwrap());
    let segments: Vec<_> = hunk["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line["segments"].clone())
        .collect();
    let segment = |text: &str, emphasized| json!({"text": text, "emphasized": emphasized});
    assert_eq!(
        segments,
        [
            json!([segment("", false)]),
            json!([segment("let timeout = ", false), segment("30", true)]),
            json!([segment("let timeout = ", false), segment("60", true)]),
            json!([segment("keep", false)]),
        ]
    );
}

fn hunk_json(hunk: DiffHunk) -> Value {
    json!({
        "from-start": hunk.from_start,
        "from-count": hunk.from_count,
        "to-start": hunk.to_start,
        "to-count": hunk.to_count,
        "lines": hunk.lines.into_iter().map(line_json).collect::<Vec<_>>(),
    })
}

fn line_json(line: DiffLine) -> Value {
    let segments: Vec<_> = line
        .segments
        .into_iter()
        .map(|segment| json!({"text": segment.text, "emphasized": segment.emphasized}))
        .collect();
    json!({
        "kind": match line.kind {
            DiffLineKind::Context => "context",
            DiffLineKind::Removed => "removed",
            DiffLineKind::Added => "added",
        },
        "from-line": line.from_line,
        "to-line": line.to_line,
        "segments": segments,
        "missing-newline": line.missing_newline,
    })
}
