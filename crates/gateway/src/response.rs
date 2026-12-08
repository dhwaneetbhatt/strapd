use std::{
    borrow::Cow,
    collections::{HashMap, hash_map::Entry},
    fmt,
    io::{self, Write},
};

use serde_json::{Value, json};
use strapd_core::sanitize::{Escape, Restorer, Selection, VaultView, try_detokenize_into};

use crate::{
    arguments::{self, Arguments},
    json::decoded,
    protocol::{self, Provider},
};

type Error = &'static str;
type Index = (u64, u64);
pub(super) const MAX_BLOCKS: usize = 256;
const MAX_RESTORED: usize = 64 * 1024 * 1024;
const TOO_LARGE: Error = "restored response too large";

struct Restoration<'view, 'vault> {
    vault: &'view VaultView<'vault>,
    remaining: usize,
}

struct Output<'a> {
    remaining: &'a mut usize,
    bytes: Vec<u8>,
}

impl<'a> Output<'a> {
    fn new(remaining: &'a mut usize) -> Self {
        Self {
            remaining,
            bytes: Vec::new(),
        }
    }

    fn into_text(self) -> String {
        String::from_utf8(self.bytes).expect("restoration and JSON serialization write UTF-8")
    }
}

impl io::Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or_else(|| io::Error::other(TOO_LARGE))?;
        let required = self.bytes.len() + bytes.len();
        if required > self.bytes.capacity() {
            let ceiling = self.bytes.len() + *self.remaining;
            let capacity = required
                .max(self.bytes.capacity().saturating_mul(2))
                .min(ceiling);
            self.bytes
                .try_reserve_exact(capacity - self.bytes.len())
                .map_err(|_| io::Error::other(TOO_LARGE))?;
        }
        self.bytes.extend_from_slice(bytes);
        *self.remaining = remaining;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl fmt::Write for Output<'_> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        self.write_all(value.as_bytes()).map_err(|_| fmt::Error)
    }
}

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

    fn push(
        &mut self,
        input: &str,
        vault: &VaultView<'_>,
        output: &mut Output<'_>,
    ) -> Result<(), Error> {
        match self {
            Self::Text(stream) => stream.try_push(vault, input, output).map_err(|_| TOO_LARGE),
            Self::Arguments(stream) => {
                stream
                    .push(input, vault, output)
                    .map_err(|error| match error {
                        arguments::Error::Depth => "upstream tool arguments nested too deeply",
                        arguments::Error::Output => TOO_LARGE,
                    })
            }
        }
    }

    fn finish(&mut self, output: &mut Output<'_>) -> Result<(), Error> {
        match self {
            Self::Text(stream) => stream.try_finish(output),
            Self::Arguments(stream) => stream.finish(output),
        }
        .map_err(|_| TOO_LARGE)
    }
}

pub struct Stream {
    provider: Provider,
    blocks: HashMap<Index, Delta>,
    limit: usize,
}

impl Stream {
    pub fn new(provider: Provider) -> Self {
        Self::with_limit(provider, MAX_RESTORED)
    }

    pub(super) fn with_limit(provider: Provider, limit: usize) -> Self {
        Self {
            provider,
            blocks: HashMap::new(),
            limit,
        }
    }

    pub fn event<'a>(
        &mut self,
        original: &'a str,
        vault: &VaultView<'_>,
    ) -> Result<Cow<'a, str>, Error> {
        if original.len() > self.limit {
            return Err(TOO_LARGE);
        }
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
        let mut restore = Restoration {
            vault,
            remaining: self.limit,
        };
        let mut extra = None;
        let changed = match self.provider {
            Provider::Anthropic => self.anthropic(&mut event, &mut restore, &mut extra)?,
            Provider::Responses => self.responses(&mut event, &mut restore, &mut extra)?,
        };
        if !changed && extra.is_none() {
            return Ok(Cow::Borrowed(original));
        }
        let mut remaining = self.limit;
        let mut output = Output::new(&mut remaining);
        if let Some(extra) = extra {
            encode(original, &extra, &mut output)?;
        }
        if changed {
            encode(original, &event, &mut output)?;
        } else {
            output
                .write_all(original.as_bytes())
                .map_err(|_| TOO_LARGE)?;
        }
        Ok(Cow::Owned(output.into_text()))
    }

    fn anthropic(
        &mut self,
        event: &mut Value,
        restore: &mut Restoration<'_, '_>,
        extra: &mut Option<Value>,
    ) -> Result<bool, Error> {
        let key = (event["index"].as_u64().unwrap_or_default(), 0);
        let kind = event["type"].as_str().unwrap_or_default();
        match kind {
            "content_block_start" => {
                let block = &mut event["content_block"];
                match block["type"].as_str() {
                    Some("text") => self.delta(&mut block["text"], key, false, restore),
                    Some("tool_use" | "server_tool_use") => {
                        restore_value_strings(&mut block["input"], restore)
                    }
                    _ => Ok(false),
                }
            }
            "content_block_delta" => match event["delta"]["type"].as_str() {
                Some("text_delta") => self.delta(&mut event["delta"]["text"], key, false, restore),
                Some("input_json_delta") => {
                    self.delta(&mut event["delta"]["partial_json"], key, true, restore)
                }
                _ => Ok(false),
            },
            "content_block_stop" => {
                if let Some(mut stream) = self.blocks.remove(&key) {
                    let arguments = matches!(stream, Delta::Arguments(_));
                    let mut output = Output::new(&mut restore.remaining);
                    stream.finish(&mut output)?;
                    let tail = output.into_text();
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
        restore: &mut Restoration<'_, '_>,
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
                self.delta(&mut event["delta"], key, false, restore)
            }
            "response.function_call_arguments.delta" => {
                self.delta(&mut event["delta"], key, true, restore)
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
                if let Some(mut stream) = self.blocks.remove(&key) {
                    let mut output = Output::new(&mut restore.remaining);
                    stream.finish(&mut output)?;
                    let tail = output.into_text();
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
                    restore_arguments(&mut event[field], restore)
                } else {
                    restore_text(&mut event[field], restore)
                }
            }
            "response.output_item.added" | "response.output_item.done" => {
                restore_response_item(&mut event["item"], restore)
            }
            "response.content_part.added" => {
                let part = &mut event["part"];
                match part["type"].as_str() {
                    Some("output_text") => self.delta(&mut part["text"], key, false, restore),
                    Some("refusal") => self.delta(&mut part["refusal"], key, false, restore),
                    _ => Ok(false),
                }
            }
            "response.content_part.done" => restore_part(&mut event["part"], restore),
            "response.completed" | "response.incomplete" => {
                restore_response_output(&mut event["response"], restore)
            }
            _ => Ok(false),
        }
    }

    fn delta(
        &mut self,
        value: &mut Value,
        key: Index,
        arguments: bool,
        restore: &mut Restoration<'_, '_>,
    ) -> Result<bool, Error> {
        let text = value.as_str().ok_or("missing upstream delta text")?;
        let full = self.blocks.len() >= MAX_BLOCKS;
        let mut output = Output::new(&mut restore.remaining);
        match self.blocks.entry(key) {
            Entry::Occupied(mut entry) => {
                entry.get_mut().push(text, restore.vault, &mut output)?;
                if matches!(entry.get(), Delta::Text(text) if !text.has_carry()) {
                    entry.remove();
                }
            }
            Entry::Vacant(entry) => {
                if !arguments && memchr::memchr(b'[', text.as_bytes()).is_none() {
                    return Ok(false);
                }
                let mut stream = Delta::new(arguments);
                stream.push(text, restore.vault, &mut output)?;
                if !matches!(&stream, Delta::Text(text) if !text.has_carry()) {
                    if full {
                        return Err("too many active upstream content blocks");
                    }
                    entry.insert(stream);
                }
            }
        }
        Ok(replace(value, output.into_text()))
    }
}

fn encode(original: &str, value: &Value, output: &mut Output<'_>) -> Result<(), Error> {
    if original.starts_with("event:") {
        let kind = value["type"].as_str().unwrap_or_default();
        writeln!(output, "event: {kind}").map_err(|_| TOO_LARGE)?;
    }
    output.write_all(b"data: ").map_err(|_| TOO_LARGE)?;
    serde_json::to_writer(&mut *output, value).map_err(|_| TOO_LARGE)?;
    output.write_all(b"\n\n").map_err(|_| TOO_LARGE)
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
    restore_body_with_limit(provider, body, vault, MAX_RESTORED)
}

pub(super) fn restore_body_with_limit<'a>(
    provider: Provider,
    body: &'a str,
    vault: &VaultView<'_>,
    limit: usize,
) -> Result<Cow<'a, str>, Error> {
    if body.len() > limit {
        return Err(TOO_LARGE);
    }
    let mut value: Value = serde_json::from_str(body).map_err(|_| "invalid upstream JSON")?;
    if !value.is_object() {
        return Err("invalid upstream JSON object");
    }
    let mut restore = Restoration {
        vault,
        remaining: limit,
    };
    let changed = match provider {
        Provider::Anthropic => {
            let Some(blocks) = value["content"].as_array_mut() else {
                return Ok(Cow::Borrowed(body));
            };
            blocks
                .iter_mut()
                .try_fold(false, |changed, block| -> Result<bool, Error> {
                    let restored = match block["type"].as_str() {
                        Some("text") => restore_text(&mut block["text"], &mut restore)?,
                        Some("tool_use" | "server_tool_use") => {
                            restore_value_strings(&mut block["input"], &mut restore)?
                        }
                        _ => false,
                    };
                    Ok(restored | changed)
                })?
        }
        Provider::Responses => restore_response_output(&mut value, &mut restore)?,
    };
    if !changed {
        return Ok(Cow::Borrowed(body));
    }
    let mut remaining = limit;
    let mut output = Output::new(&mut remaining);
    serde_json::to_writer(&mut output, &value).map_err(|_| TOO_LARGE)?;
    Ok(Cow::Owned(output.into_text()))
}

fn restore_response_output(
    value: &mut Value,
    restore: &mut Restoration<'_, '_>,
) -> Result<bool, Error> {
    let Some(items) = value.get_mut("output").and_then(Value::as_array_mut) else {
        return Ok(false);
    };
    items.iter_mut().try_fold(false, |changed, item| {
        restore_response_item(item, restore).map(|restored| restored | changed)
    })
}

fn restore_response_item(
    item: &mut Value,
    restore: &mut Restoration<'_, '_>,
) -> Result<bool, Error> {
    match item["type"].as_str() {
        Some("message" | "agent_message") => {
            let Some(parts) = item["content"].as_array_mut() else {
                return Ok(false);
            };
            parts.iter_mut().try_fold(false, |changed, part| {
                Ok(changed | restore_part(part, restore)?)
            })
        }
        Some("function_call") => restore_arguments(&mut item["arguments"], restore),
        Some("custom_tool_call") => restore_text(&mut item["input"], restore),
        Some("web_search_call") => {
            let Some(action) = item.get_mut("action") else {
                return Ok(false);
            };
            let Some(fields) = action["type"]
                .as_str()
                .and_then(protocol::web_search_fields)
            else {
                return Ok(false);
            };
            fields.iter().try_fold(false, |changed, &field| {
                let Some(value) = action.get_mut(field) else {
                    return Ok(changed);
                };
                let restored = if field == "sources" {
                    restore_search_sources(value, restore)?
                } else {
                    restore_value_strings(value, restore)?
                };
                Ok(changed | restored)
            })
        }
        _ => Ok(false),
    }
}

fn restore_search_sources(
    value: &mut Value,
    restore: &mut Restoration<'_, '_>,
) -> Result<bool, Error> {
    let Some(sources) = value.as_array_mut() else {
        return Ok(false);
    };
    sources.iter_mut().try_fold(false, |changed, source| {
        let Some(url) = source.get_mut("url") else {
            return Ok(changed);
        };
        Ok(changed | restore_text(url, restore)?)
    })
}

fn restore_part(part: &mut Value, restore: &mut Restoration<'_, '_>) -> Result<bool, Error> {
    match part["type"].as_str() {
        Some("input_text" | "output_text") => restore_text(&mut part["text"], restore),
        Some("refusal") => restore_text(&mut part["refusal"], restore),
        _ => Ok(false),
    }
}

fn restore_arguments(value: &mut Value, restore: &mut Restoration<'_, '_>) -> Result<bool, Error> {
    let Some(input) = value.as_str().filter(|input| !input.is_empty()) else {
        return Ok(false);
    };
    let mut output = Output::new(&mut restore.remaining);
    let mut copied = 0;
    for leaf in protocol::argument_strings(input)? {
        let text = decoded(&input[leaf.range.clone()])?;
        let Some(text) = restore_string(&text, restore.vault, *output.remaining)? else {
            continue;
        };
        output
            .write_all(&input.as_bytes()[copied..leaf.range.start])
            .map_err(|_| TOO_LARGE)?;
        serde_json::to_writer(&mut output, &text).map_err(|_| TOO_LARGE)?;
        copied = leaf.range.end;
    }
    if copied == 0 {
        return Ok(false);
    }
    output
        .write_all(&input.as_bytes()[copied..])
        .map_err(|_| TOO_LARGE)?;
    Ok(replace(value, output.into_text()))
}

fn restore_value_strings(
    value: &mut Value,
    restore: &mut Restoration<'_, '_>,
) -> Result<bool, Error> {
    match value {
        Value::Array(items) => items.iter_mut().try_fold(false, |changed, item| {
            Ok(changed | restore_value_strings(item, restore)?)
        }),
        Value::Object(fields) => fields.values_mut().try_fold(false, |changed, item| {
            Ok(changed | restore_value_strings(item, restore)?)
        }),
        Value::String(_) => restore_text(value, restore),
        _ => Ok(false),
    }
}

fn restore_text(value: &mut Value, restore: &mut Restoration<'_, '_>) -> Result<bool, Error> {
    let Some(text) = value.as_str() else {
        return Ok(false);
    };
    let Some(text) = restore_string(text, restore.vault, restore.remaining)? else {
        return Ok(false);
    };
    restore.remaining -= text.len();
    Ok(replace(value, text))
}

fn restore_string(
    input: &str,
    vault: &VaultView<'_>,
    mut limit: usize,
) -> Result<Option<String>, Error> {
    let mut output = Output::new(&mut limit);
    let restored = try_detokenize_into(input, vault, Selection::ALL, Escape::None, &mut output)
        .map_err(|_| TOO_LARGE)?;
    Ok(restored.then(|| output.into_text()))
}

fn replace(value: &mut Value, restored: String) -> bool {
    if value.as_str() == Some(restored.as_str()) {
        return false;
    }
    *value = Value::String(restored);
    true
}
