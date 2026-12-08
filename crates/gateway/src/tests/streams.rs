use serde_json::{Value, json};
use strapd_core::sanitize::{Selection, Vault, VaultView, tokenize};

use crate::{
    protocol::Provider,
    response::{self, Stream},
};

fn vault() -> Vec<u8> {
    let mut vault = Vault::default();
    tokenize(r#"password='fixture\value'"#, Selection::ALL, &mut vault).unwrap();
    vault.to_bytes().unwrap()
}

fn data(frame: &str) -> impl Iterator<Item = Value> + '_ {
    frame
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|line| serde_json::from_str(line).unwrap())
}

#[test]
fn tool_json_matches_nonstreaming_at_every_split_and_preserves_keys() {
    let vault = vault();
    let view = VaultView::new(&vault).unwrap();
    let arguments = r#"{"[PASSWORD_1]":["\u005bPASSWORD_1]",1]}"#;
    let body = json!({"output":[{"type":"function_call","arguments":arguments}]}).to_string();
    let restored = response::restore_body(Provider::Responses, &body, &view).unwrap();
    let restored: Value = serde_json::from_str(&restored).unwrap();
    let expected: Value =
        serde_json::from_str(restored["output"][0]["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(expected, json!({"[PASSWORD_1]":["fixture\\value",1]}));

    for split in 0..=arguments.len() {
        let mut stream = Stream::new(Provider::Responses);
        let mut output = String::new();
        for part in [&arguments[..split], &arguments[split..]] {
            let frame = format!(
                "data: {}\n\n",
                json!({"type":"response.function_call_arguments.delta","output_index":0,"delta":part})
            );
            let restored = stream.event(&frame, &view).unwrap();
            for event in data(&restored) {
                output.push_str(event["delta"].as_str().unwrap());
            }
        }
        assert_eq!(
            serde_json::from_str::<Value>(&output).unwrap(),
            expected,
            "split at {split}"
        );
    }
}

#[test]
fn initial_block_text_and_partial_literal_are_restored_without_touching_thinking() {
    let vault = vault();
    let view = VaultView::new(&vault).unwrap();
    let mut stream = Stream::new(Provider::Anthropic);
    let initial = "event: content_block_start\r\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"[PASSWORD_1][PASS\"}}\n\r\n";
    assert_eq!(response::frame_end(initial.as_bytes()), Some(initial.len()));
    let restored = stream.event(initial, &view).unwrap();
    assert_eq!(
        data(&restored).next().unwrap()["content_block"]["text"],
        "fixture\\value"
    );
    let signed = "event: content_block_delta\ndata: { \"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"[PASSWORD_1]\"}}\n\n";
    assert_eq!(stream.event(signed, &view).unwrap(), signed);
    let stop = "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n";
    let finished = stream.event(stop, &view).unwrap();
    assert_eq!(data(&finished).next().unwrap()["delta"]["text"], "[PASS");
    assert!(finished.ends_with(stop));
}

proptest::proptest! {
    #[test]
    fn arbitrary_tool_event_splits_match_whole_restoration(
        mut cuts in proptest::collection::vec(0usize..65, 0..20)
    ) {
        let vault = vault();
        let view = VaultView::new(&vault).unwrap();
        let arguments = r#"{"[PASSWORD_1]":["\u005bPASSWORD_1]","literal \u0061","[PASS"]}"#;
        cuts.retain(|&cut| cut <= arguments.len());
        cuts.sort_unstable();
        let mut cursor = 0;
        let mut stream = Stream::new(Provider::Anthropic);
        let mut output = String::new();
        for end in cuts.into_iter().chain([arguments.len()]) {
            let frame = format!("data: {}\n\n", json!({"type":"content_block_delta","index":0,
                "delta":{"type":"input_json_delta","partial_json":&arguments[cursor..end]}}));
            let restored = stream.event(&frame, &view).unwrap();
            output.push_str(data(&restored).next().unwrap()["delta"]["partial_json"].as_str().unwrap());
            cursor = end;
        }
        let result: Value = serde_json::from_str(&output).unwrap();
        proptest::prop_assert_eq!(result, json!({"[PASSWORD_1]":["fixture\\value","literal a","[PASS"]}));
        proptest::prop_assert!(output.contains(r#"literal \u0061"#));
    }
}

#[test]
fn responses_initial_content_and_delta_share_token_state() {
    let vault = vault();
    let view = VaultView::new(&vault).unwrap();
    for (part, field) in [("output_text", "text"), ("refusal", "refusal")] {
        let mut stream = Stream::new(Provider::Responses);
        let added = json!({"type":"response.content_part.added","output_index":1,
            "content_index":2,"part":{"type":part,(field):"prefix [PASS"}});
        let delta = json!({"type":format!("response.{part}.delta"),"output_index":1,
            "content_index":2,"delta":"WORD_1]"});
        let initial = stream
            .event(&format!("data: {added}\n\n"), &view)
            .unwrap()
            .into_owned();
        let restored = stream
            .event(&format!("data: {delta}\n\n"), &view)
            .unwrap()
            .into_owned();
        assert_eq!(data(&initial).next().unwrap()["part"][field], "prefix ");
        assert_eq!(data(&restored).next().unwrap()["delta"], "fixture\\value");
    }
}

#[test]
fn anthropic_server_tool_inputs_match_stream_restoration() {
    let vault = vault();
    let view = VaultView::new(&vault).unwrap();
    let block = json!({"type":"server_tool_use","id":"srvtoolu_fixture","name":"web_search",
        "input":{"query":"[PASSWORD_1]"}});
    let response = json!({"content":[block]}).to_string();
    let restored = response::restore_body(Provider::Anthropic, &response, &view).unwrap();
    let restored: Value = serde_json::from_str(&restored).unwrap();
    let mut stream = Stream::new(Provider::Anthropic);
    let event = json!({"type":"content_block_start","index":0,"content_block":block});
    let event = format!("data: {event}\n\n");
    let streamed = stream.event(&event, &view).unwrap();
    assert_eq!(
        restored["content"][0],
        data(&streamed).next().unwrap()["content_block"]
    );
    assert_eq!(restored["content"][0]["input"]["query"], "fixture\\value");
}

#[test]
fn responses_restores_web_search_text_but_preserves_metadata() {
    let vault = vault();
    let view = VaultView::new(&vault).unwrap();
    let body = json!({"output":[{"type":"web_search_call","id":"ws_[PASSWORD_1]",
        "action":{"type":"search","queries":["[PASSWORD_1]"],
        "sources":[{"url":"https://example.test/[PASSWORD_1]"}]}}]})
    .to_string();
    let restored = response::restore_body(Provider::Responses, &body, &view).unwrap();
    let parsed: Value = serde_json::from_str(&restored).unwrap();
    let search = &parsed["output"][0];
    assert_eq!(search["id"], "ws_[PASSWORD_1]");
    assert_eq!(search["action"]["queries"][0], "fixture\\value");
    assert_eq!(
        search["action"]["sources"][0]["url"],
        "https://example.test/fixture\\value"
    );
}

#[test]
fn responses_restores_subagent_text_and_keeps_encrypted_content() {
    let vault = vault();
    let view = VaultView::new(&vault).unwrap();
    let item = json!({"type":"agent_message","id":"amsg_fixture","author":"agent-one","recipient":"agent-two","content":[
        {"type":"input_text","text":"[PASSWORD_1]"},
        {"type":"encrypted_content","encrypted_content":"[PASSWORD_1]"}
    ]});
    let mut stream = Stream::new(Provider::Responses);
    let event = format!(
        "data: {}\n\n",
        json!({"type":"response.output_item.done","item":item})
    );
    let restored = stream.event(&event, &view).unwrap();
    let mut expected = item;
    expected["content"][0]["text"] = json!("fixture\\value");
    assert_eq!(data(&restored).next().unwrap()["item"], expected);
}

#[test]
fn response_limits_include_json_escaping_and_stream_framing() {
    let mut vault = Vault::default();
    let fixture = r"fixture\path\for\testing".repeat(16);
    tokenize(&format!("password='{fixture}'"), Selection::ALL, &mut vault).unwrap();
    let bytes = vault.to_bytes().unwrap();
    let view = VaultView::new(&bytes).unwrap();
    let body = json!({"output":[{"type":"function_call","arguments":
        r#"{"path":"[PASSWORD_1]"}"#}]})
    .to_string();
    let restored = response::restore_body(Provider::Responses, &body, &view).unwrap();
    assert!(restored.len() > body.len());
    assert_eq!(
        response::restore_body_with_limit(Provider::Responses, &body, &view, restored.len()),
        Ok(restored.clone())
    );
    assert_eq!(
        response::restore_body_with_limit(Provider::Responses, &body, &view, restored.len() - 1),
        Err("restored response too large")
    );

    let frame = format!(
        "data: {}\n\n",
        json!({"type":"response.output_text.delta",
        "output_index":0,"delta":"[PASSWORD_1]"})
    );
    let mut stream = Stream::with_limit(Provider::Responses, frame.len());
    assert_eq!(
        stream.event(&frame, &view),
        Err("restored response too large")
    );
    let mut stream = Stream::new(Provider::Responses);
    assert!(stream.event(&frame, &view).unwrap().len() > frame.len());
}

#[test]
fn buffered_restore_shares_one_limit_across_content_blocks() {
    let mut vault = Vault::default();
    let fixture = "fixture-value-".repeat(16);
    tokenize(&format!("password='{fixture}'"), Selection::ALL, &mut vault).unwrap();
    let bytes = vault.to_bytes().unwrap();
    let view = VaultView::new(&bytes).unwrap();
    let body = json!({"content":[
        {"type":"text","text":"[PASSWORD_1]"},
        {"type":"text","text":"[PASSWORD_1]"}
    ]})
    .to_string();
    assert_eq!(
        response::restore_body_with_limit(Provider::Anthropic, &body, &view, fixture.len() + 100),
        Err("restored response too large")
    );
    assert!(response::restore_body(Provider::Anthropic, &body, &view).is_ok());
}

#[test]
fn unexpected_upstream_shapes_do_not_panic() {
    let vault = vault();
    let view = VaultView::new(&vault).unwrap();
    assert!(response::restore_body(Provider::Anthropic, "123", &view).is_err());
    assert!(response::restore_body(Provider::Responses, "123", &view).is_err());
    let mut stream = Stream::new(Provider::Responses);
    let event =
        "data: {\"type\":\"response.completed\",\"response\":123,\"ignored\":\"[PASSWORD_1]\"}\n\n";
    assert_eq!(stream.event(event, &view).unwrap(), event);
}

#[test]
fn active_tool_blocks_release_capacity_on_completion() {
    let vault = vault();
    let view = VaultView::new(&vault).unwrap();
    let mut stream = Stream::new(Provider::Responses);
    let frame = |index, part: &str| {
        format!(
            "data: {}\n\n",
            json!({
                "type":"response.function_call_arguments.delta","output_index":index,"delta":part
            })
        )
    };
    for index in 0..response::MAX_BLOCKS {
        stream.event(&frame(index, "{"), &view).unwrap();
    }
    let complete_text = format!(
        "data: {}\n\n",
        json!({"type":"response.output_text.delta",
        "output_index":response::MAX_BLOCKS,"delta":"[PASSWORD_1]"})
    );
    let restored = stream.event(&complete_text, &view).unwrap();
    assert_eq!(data(&restored).next().unwrap()["delta"], "fixture\\value");
    let extra = frame(response::MAX_BLOCKS, "{}");
    assert_eq!(
        stream.event(&extra, &view),
        Err("too many active upstream content blocks")
    );
    stream.event(&frame(0, "}"), &view).unwrap();
    stream.event("data: {\"type\":\"response.function_call_arguments.done\",\"output_index\":0,\"arguments\":\"{}\"}\n\n", &view).unwrap();
    assert_eq!(stream.event(&extra, &view).unwrap(), extra);
}

#[test]
fn streamed_argument_depth_counts_across_events() {
    let vault = vault();
    let view = VaultView::new(&vault).unwrap();
    let frame = |part: &str| {
        format!(
            "data: {}\n\n",
            json!({"type":"content_block_delta","index":0,
        "delta":{"type":"input_json_delta","partial_json":part}})
        )
    };
    let open = frame(&"[".repeat(crate::json::MAX_DEPTH));
    let close = frame(&"]".repeat(crate::json::MAX_DEPTH));
    let mut stream = Stream::new(Provider::Anthropic);
    let leaf = frame("true");
    let nested = format!(
        "{}true{}",
        "[".repeat(crate::json::MAX_DEPTH),
        "]".repeat(crate::json::MAX_DEPTH)
    );
    assert!(crate::json::Node::parse(&nested).is_ok());
    assert!(crate::json::Node::parse(&format!("[{nested}]")).is_err());
    for part in [&open, &leaf, &close, &open] {
        assert_eq!(stream.event(part, &view).unwrap(), part.as_str());
    }
    assert_eq!(
        stream.event(&frame("{}"), &view),
        Err("upstream tool arguments nested too deeply")
    );
}
