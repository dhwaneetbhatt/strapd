use std::{borrow::Cow, collections::HashMap};

use serde_json::{Value, json};
use strapd_core::sanitize::{Escape, Restorer, Selection, VaultView, detokenize};

use crate::{
    arguments::Arguments,
    protocol::{self, Provider},
};

type Error = &'static str;
type Index = (u64, u64);

enum Delta {
    Text(Restorer),
    Arguments(Arguments),
}

impl Delta {
    fn new(arguments: bool) -> Self {
        if arguments {
            Self::Arguments(Arguments::default())
        } else {
            Self::Text(Restorer::new(Selection::ALL, Escape::None))
        }
    }

    fn push(&mut self, input: &str, vault: &VaultView<'_>) -> String {
        let mut output = String::with_capacity(input.len());
        match self {
            Self::Text(stream) => stream.push(vault, input, &mut output),
            Self::Arguments(stream) => stream.push(input, vault, &mut output),
        }
        output
    }

    fn finish(mut self) -> String {
        let mut output = String::new();
        match &mut self {
            Self::Text(stream) => stream.finish(&mut output),
            Self::Arguments(stream) => stream.finish(&mut output),
        }
        output
    }
}

pub struct Stream {
    provider: Provider,
    blocks: HashMap<Index, Delta>,
}

impl Stream {
    pub fn new(provider: Provider) -> Self {
        Self {
            provider,
            blocks: HashMap::new(),
        }
    }

    pub fn event<'a>(
        &mut self,
        original: &'a str,
        vault: &VaultView<'_>,
    ) -> Result<Cow<'a, str>, Error> {
        if self.blocks.is_empty()
            && memchr::memchr2(b'[', b'\\', original.as_bytes()).is_none()
            && !original.contains("input_json_delta")
            && !original.contains("function_call_arguments.delta")
        {
            return Ok(Cow::Borrowed(original));
        }
        let data: Vec<_> = original
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .collect();
        if data.is_empty() || data == ["[DONE]"] {
            return Ok(Cow::Borrowed(original));
        }
        let mut event: Value =
            serde_json::from_str(&data.join("\n")).map_err(|_| "invalid upstream event")?;
        let mut extra = None;
        let changed = match self.provider {
            Provider::Anthropic => self.anthropic(&mut event, vault, &mut extra)?,
            Provider::Responses => self.responses(&mut event, vault, &mut extra)?,
        };
        let mut output = extra.map_or_else(String::new, |extra| encode(original, &extra));
        if changed {
            output.push_str(&encode(original, &event));
        } else if !output.is_empty() {
            output.push_str(original);
        } else {
            return Ok(Cow::Borrowed(original));
        }
        Ok(Cow::Owned(output))
    }

    fn anthropic(
        &mut self,
        event: &mut Value,
        vault: &VaultView<'_>,
        extra: &mut Option<Value>,
    ) -> Result<bool, Error> {
        let key = (event["index"].as_u64().unwrap_or_default(), 0);
        let kind = event["type"].as_str().unwrap_or_default();
        match kind {
            "content_block_start" => {
                let block = &mut event["content_block"];
                match block["type"].as_str() {
                    Some("text") => self.delta(&mut block["text"], key, false, vault),
                    Some("tool_use" | "server_tool_use") => {
                        Ok(restore_value_strings(&mut block["input"], vault))
                    }
                    _ => Ok(false),
                }
            }
            "content_block_delta" => match event["delta"]["type"].as_str() {
                Some("text_delta") => self.delta(&mut event["delta"]["text"], key, false, vault),
                Some("input_json_delta") => {
                    self.delta(&mut event["delta"]["partial_json"], key, true, vault)
                }
                _ => Ok(false),
            },
            "content_block_stop" => {
                if let Some(stream) = self.blocks.remove(&key) {
                    let arguments = matches!(stream, Delta::Arguments(_));
                    let tail = stream.finish();
                    if !tail.is_empty() {
                        let (kind, field) = if arguments {
                            ("input_json_delta", "partial_json")
                        } else {
                            ("text_delta", "text")
                        };
                        *extra = Some(json!({"type":"content_block_delta","index":key.0,
                            "delta":{"type":kind,(field):tail}}));
                    }
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    fn responses(
        &mut self,
        event: &mut Value,
        vault: &VaultView<'_>,
        extra: &mut Option<Value>,
    ) -> Result<bool, Error> {
        let key = (
            event["output_index"].as_u64().unwrap_or_default(),
            event["content_index"].as_u64().unwrap_or_default(),
        );
        match event["type"].as_str().unwrap_or_default() {
            "response.output_text.delta"
            | "response.refusal.delta"
            | "response.custom_tool_call_input.delta" => {
                self.delta(&mut event["delta"], key, false, vault)
            }
            "response.function_call_arguments.delta" => {
                self.delta(&mut event["delta"], key, true, vault)
            }
            kind @ ("response.output_text.done"
            | "response.refusal.done"
            | "response.function_call_arguments.done"
            | "response.custom_tool_call_input.done") => {
                let field = match kind {
                    "response.output_text.done" => "text",
                    "response.refusal.done" => "refusal",
                    "response.function_call_arguments.done" => "arguments",
                    _ => "input",
                };
                if let Some(stream) = self.blocks.remove(&key) {
                    let tail = stream.finish();
                    if !tail.is_empty() {
                        let mut delta = event.clone();
                        delta["type"] = Value::String(kind.replace(".done", ".delta"));
                        delta
                            .as_object_mut()
                            .expect("event is an object")
                            .remove(field);
                        delta["delta"] = Value::String(tail);
                        *extra = Some(delta);
                    }
                }
                if field == "arguments" {
                    restore_arguments(&mut event[field], vault)
                } else {
                    Ok(restore_text(&mut event[field], vault))
                }
            }
            "response.output_item.added" | "response.output_item.done" => {
                restore_response_item(&mut event["item"], vault)
            }
            "response.content_part.added" => {
                let part = &mut event["part"];
                match part["type"].as_str() {
                    Some("output_text") => self.delta(&mut part["text"], key, false, vault),
                    Some("refusal") => self.delta(&mut part["refusal"], key, false, vault),
                    _ => Ok(false),
                }
            }
            "response.content_part.done" => Ok(restore_part(&mut event["part"], vault)),
            "response.completed" | "response.incomplete" => {
                restore_response_output(&mut event["response"], vault)
            }
            _ => Ok(false),
        }
    }

    fn delta(
        &mut self,
        value: &mut Value,
        key: Index,
        arguments: bool,
        vault: &VaultView<'_>,
    ) -> Result<bool, Error> {
        let text = value.as_str().ok_or("missing upstream delta text")?;
        if !arguments
            && !self.blocks.contains_key(&key)
            && memchr::memchr(b'[', text.as_bytes()).is_none()
        {
            return Ok(false);
        }
        let stream = self
            .blocks
            .entry(key)
            .or_insert_with(|| Delta::new(arguments));
        let restored = stream.push(text, vault);
        if matches!(stream, Delta::Text(text) if !text.has_carry()) {
            self.blocks.remove(&key);
        }
        Ok(replace(value, restored))
    }
}

fn encode(original: &str, value: &Value) -> String {
    let kind = value["type"].as_str().unwrap_or_default();
    if original.starts_with("event:") {
        format!("event: {kind}\ndata: {value}\n\n")
    } else {
        format!("data: {value}\n\n")
    }
}

pub fn frame_end(bytes: &[u8]) -> Option<usize> {
    let mut start = 0;
    while let Some(relative) = memchr::memchr(b'\n', &bytes[start..]) {
        let newline = start + relative;
        let text_end = newline - usize::from(newline > start && bytes[newline - 1] == b'\r');
        if text_end == start {
            return Some(newline + 1);
        }
        start = newline + 1;
    }
    None
}

pub fn restore_body<'a>(
    provider: Provider,
    body: &'a str,
    vault: &VaultView<'_>,
) -> Result<Cow<'a, str>, Error> {
    let mut value: Value = serde_json::from_str(body).map_err(|_| "invalid upstream JSON")?;
    if !value.is_object() {
        return Err("invalid upstream JSON object");
    }
    let changed = match provider {
        Provider::Anthropic => {
            let Some(blocks) = value["content"].as_array_mut() else {
                return Ok(Cow::Borrowed(body));
            };
            blocks.iter_mut().fold(false, |changed, block| {
                let restored = match block["type"].as_str() {
                    Some("text") => restore_text(&mut block["text"], vault),
                    Some("tool_use" | "server_tool_use") => {
                        restore_value_strings(&mut block["input"], vault)
                    }
                    _ => false,
                };
                restored | changed
            })
        }
        Provider::Responses => restore_response_output(&mut value, vault)?,
    };
    Ok(if changed {
        Cow::Owned(value.to_string())
    } else {
        Cow::Borrowed(body)
    })
}

fn restore_response_output(value: &mut Value, vault: &VaultView<'_>) -> Result<bool, Error> {
    let Some(items) = value.get_mut("output").and_then(Value::as_array_mut) else {
        return Ok(false);
    };
    items.iter_mut().try_fold(false, |changed, item| {
        restore_response_item(item, vault).map(|restored| restored | changed)
    })
}

fn restore_response_item(item: &mut Value, vault: &VaultView<'_>) -> Result<bool, Error> {
    match item["type"].as_str() {
        Some("message" | "agent_message") => {
            Ok(item["content"].as_array_mut().is_some_and(|parts| {
                parts
                    .iter_mut()
                    .fold(false, |changed, part| restore_part(part, vault) | changed)
            }))
        }
        Some("function_call") => restore_arguments(&mut item["arguments"], vault),
        Some("custom_tool_call") => Ok(restore_text(&mut item["input"], vault)),
        Some("web_search_call") => {
            let Some(action) = item.get_mut("action") else {
                return Ok(false);
            };
            let fields = action["type"]
                .as_str()
                .and_then(protocol::web_search_fields);
            Ok(fields.is_some_and(|fields| {
                fields.iter().fold(false, |changed, field| {
                    let restored = action.get_mut(field).is_some_and(|value| {
                        if *field == "sources" {
                            value.as_array_mut().is_some_and(|sources| {
                                sources.iter_mut().fold(false, |changed, source| {
                                    source
                                        .get_mut("url")
                                        .is_some_and(|url| restore_text(url, vault))
                                        | changed
                                })
                            })
                        } else {
                            restore_value_strings(value, vault)
                        }
                    });
                    changed | restored
                })
            }))
        }
        _ => Ok(false),
    }
}

fn restore_part(part: &mut Value, vault: &VaultView<'_>) -> bool {
    match part["type"].as_str() {
        Some("input_text" | "output_text") => restore_text(&mut part["text"], vault),
        Some("refusal") => restore_text(&mut part["refusal"], vault),
        _ => false,
    }
}

fn restore_arguments(value: &mut Value, vault: &VaultView<'_>) -> Result<bool, Error> {
    let Some(input) = value.as_str().filter(|input| !input.is_empty()) else {
        return Ok(false);
    };
    let restored = protocol::edit_arguments(input, |text| {
        Ok(
            match detokenize(text, vault, Selection::ALL, Escape::None) {
                Cow::Borrowed(_) => None,
                Cow::Owned(text) => Some(text),
            },
        )
    })?;
    Ok(match restored {
        Cow::Borrowed(_) => false,
        Cow::Owned(restored) => replace(value, restored),
    })
}

fn restore_value_strings(value: &mut Value, vault: &VaultView<'_>) -> bool {
    match value {
        Value::Array(items) => items.iter_mut().fold(false, |changed, item| {
            restore_value_strings(item, vault) | changed
        }),
        Value::Object(fields) => fields.values_mut().fold(false, |changed, item| {
            restore_value_strings(item, vault) | changed
        }),
        Value::String(_) => restore_text(value, vault),
        _ => false,
    }
}

fn restore_text(value: &mut Value, vault: &VaultView<'_>) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    match detokenize(text, vault, Selection::ALL, Escape::None) {
        Cow::Borrowed(_) => false,
        Cow::Owned(restored) => replace(value, restored),
    }
}

fn replace(value: &mut Value, restored: String) -> bool {
    if value.as_str() == Some(restored.as_str()) {
        return false;
    }
    *value = Value::String(restored);
    true
}
