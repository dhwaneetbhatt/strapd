use std::borrow::Cow;
use std::ops::Range;

use crate::json::{self, Error, Kind, Node};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Provider {
    Anthropic,
    Responses,
}

impl Provider {
    pub fn request_leaves(self, input: &str) -> Result<Vec<Leaf>, Error> {
        let root = Node::parse(input)?;
        let mut leaves = Vec::new();
        match self {
            Self::Anthropic => {
                if let Some(system) = root.field(input, "system")? {
                    anthropic_content(input, system, &mut leaves)?;
                }
                let messages = root.field(input, "messages")?.ok_or("missing messages")?;
                for message in array(messages)? {
                    let content = message
                        .field(input, "content")?
                        .ok_or("missing message content")?;
                    anthropic_content(input, content, &mut leaves)?;
                }
            }
            Self::Responses => {
                if let Some(instructions) = root.field(input, "instructions")? {
                    text(instructions, &mut leaves)?;
                }
                let items = root.field(input, "input")?.ok_or("missing input")?;
                match &items.kind {
                    Kind::String => text(items, &mut leaves)?,
                    Kind::Array(items) => {
                        for item in items {
                            responses_item(input, item, &mut leaves)?;
                        }
                    }
                    _ => return Err("invalid Responses input"),
                }
            }
        }
        leaves.sort_unstable_by_key(|leaf| leaf.range.start);
        Ok(leaves)
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub enum Format {
    Text,
    Arguments,
}

pub struct Leaf {
    pub range: Range<usize>,
    pub format: Format,
}

fn array(node: &Node) -> Result<&[Node], Error> {
    match &node.kind {
        Kind::Array(items) => Ok(items),
        _ => Err("expected JSON array"),
    }
}

fn text(node: &Node, leaves: &mut Vec<Leaf>) -> Result<(), Error> {
    if !matches!(node.kind, Kind::String) {
        return Err("expected text content");
    }
    leaves.push(Leaf {
        range: node.range.clone(),
        format: Format::Text,
    });
    Ok(())
}

fn text_field(input: &str, node: &Node, key: &str, leaves: &mut Vec<Leaf>) -> Result<(), Error> {
    text(node.field(input, key)?.ok_or("missing text field")?, leaves)
}

fn value_strings(node: &Node, leaves: &mut Vec<Leaf>) {
    match &node.kind {
        Kind::String => leaves.push(Leaf {
            range: node.range.clone(),
            format: Format::Text,
        }),
        Kind::Array(items) => items.iter().for_each(|item| value_strings(item, leaves)),
        Kind::Object(fields) => fields
            .iter()
            .for_each(|(_, value)| value_strings(value, leaves)),
        Kind::Scalar => {}
    }
}

fn warn_unscanned_attachment() {
    static WARNED: std::sync::Once = std::sync::Once::new();
    WARNED.call_once(|| eprintln!("strapd-gateway: Claude attachment detected. Images, binary documents, and attachment URLs can reach the provider without redaction."));
}

fn anthropic_content(input: &str, content: &Node, leaves: &mut Vec<Leaf>) -> Result<(), Error> {
    if matches!(content.kind, Kind::String) {
        return text(content, leaves);
    }
    for block in array(content)? {
        let kind = block
            .field(input, "type")?
            .ok_or("missing content block type")?
            .string(input)?;
        match kind.as_ref() {
            "text" => text_field(input, block, "text", leaves)?,
            "tool_use" | "server_tool_use" => {
                let arguments = block.field(input, "input")?.ok_or("missing tool input")?;
                arguments.object()?;
                value_strings(arguments, leaves);
            }
            "tool_result" => {
                let content = block
                    .field(input, "content")?
                    .ok_or("missing tool result")?;
                anthropic_content(input, content, leaves)?;
            }
            "document" => {
                let source = block
                    .field(input, "source")?
                    .ok_or("missing document source")?;
                let kind = source
                    .field(input, "type")?
                    .ok_or("missing document source type")?
                    .string(input)?;
                match kind.as_ref() {
                    "text" => text_field(input, source, "data", leaves)?,
                    "content" => {
                        let content = source
                            .field(input, "content")?
                            .ok_or("missing document content")?;
                        anthropic_content(input, content, leaves)?;
                    }
                    "base64" | "url" => warn_unscanned_attachment(),
                    _ => return Err("unsupported document source"),
                }
                for field in ["title", "context"] {
                    if let Some(value) = block.field(input, field)? {
                        text(value, leaves)?;
                    }
                }
            }
            "image" => warn_unscanned_attachment(),
            "thinking" | "redacted_thinking" => {}
            _ => {
                for (key, value) in block.object()? {
                    if !matches!(
                        json::decoded(&input[key.clone()])?.as_ref(),
                        "type" | "id" | "tool_use_id" | "cache_control"
                    ) {
                        value_strings(value, leaves);
                    }
                }
            }
        }
    }
    Ok(())
}

fn responses_item(input: &str, item: &Node, leaves: &mut Vec<Leaf>) -> Result<(), Error> {
    let kind = item
        .field(input, "type")?
        .map(|node| node.string(input))
        .transpose()?;
    match kind.as_deref() {
        None | Some("message") => responses_content(
            input,
            item.field(input, "content")?
                .ok_or("missing message content")?,
            leaves,
        ),
        Some("agent_message") => responses_agent_message(input, item, leaves),
        Some("function_call") => {
            let arguments = item
                .field(input, "arguments")?
                .ok_or("missing function arguments")?;
            arguments.string(input)?;
            leaves.push(Leaf {
                range: arguments.range.clone(),
                format: Format::Arguments,
            });
            Ok(())
        }
        Some("custom_tool_call") => text_field(input, item, "input", leaves),
        Some("function_call_output" | "custom_tool_call_output") => responses_content(
            input,
            item.field(input, "output")?.ok_or("missing tool output")?,
            leaves,
        ),
        Some("web_search_call") => web_search_action(input, item, leaves),
        Some("reasoning" | "compaction" | "additional_tools" | "item_reference") => Ok(()),
        _ => Err("unsupported Responses input item"),
    }
}

fn responses_agent_message(input: &str, item: &Node, leaves: &mut Vec<Leaf>) -> Result<(), Error> {
    let content = item
        .field(input, "content")?
        .ok_or("missing agent message content")?;
    for part in array(content)? {
        let kind = part
            .field(input, "type")?
            .ok_or("missing agent message part type")?
            .string(input)?;
        match kind.as_ref() {
            "input_text" => text_field(input, part, "text", leaves)?,
            "encrypted_content" => {
                part.field(input, "encrypted_content")?
                    .ok_or("missing encrypted agent message content")?
                    .string(input)?;
            }
            _ => return Err("unsupported Responses agent message part"),
        }
    }
    Ok(())
}

fn web_search_action(input: &str, item: &Node, leaves: &mut Vec<Leaf>) -> Result<(), Error> {
    let Some(action) = item.field(input, "action")? else {
        return Ok(());
    };
    if &input[action.range.clone()] == "null" {
        return Ok(());
    }
    let kind = action
        .field(input, "type")?
        .ok_or("missing web search action type")?
        .string(input)?;
    let fields = web_search_fields(&kind).ok_or("unsupported web search action")?;
    for &field in fields {
        let Some(value) = action.field(input, field)? else {
            continue;
        };
        if &input[value.range.clone()] == "null" {
            continue;
        }
        if field == "queries" {
            for query in array(value)? {
                text(query, leaves)?;
            }
        } else if field == "sources" {
            for source in array(value)? {
                text_field(input, source, "url", leaves)?;
            }
        } else {
            text(value, leaves)?;
        }
    }
    Ok(())
}

pub fn web_search_fields(kind: &str) -> Option<&'static [&'static str]> {
    match kind {
        "search" => Some(&["query", "queries", "sources"]),
        "find_in_page" => Some(&["pattern", "url"]),
        "open_page" => Some(&["url"]),
        _ => None,
    }
}

fn responses_content(input: &str, node: &Node, leaves: &mut Vec<Leaf>) -> Result<(), Error> {
    if matches!(node.kind, Kind::String) {
        return text(node, leaves);
    }
    for part in array(node)? {
        let kind = part
            .field(input, "type")?
            .ok_or("missing content part type")?
            .string(input)?;
        match kind.as_ref() {
            "input_text" | "output_text" => text_field(input, part, "text", leaves)?,
            "refusal" => text_field(input, part, "refusal", leaves)?,
            "input_image" | "input_file" => return Err("unsupported Responses binary content"),
            _ => return Err("unsupported Responses content part"),
        }
    }
    Ok(())
}

pub fn edit_arguments<'a>(
    input: &'a str,
    mut edit: impl FnMut(&str) -> Result<Option<String>, Error>,
) -> Result<Cow<'a, str>, Error> {
    let mut changes = Vec::new();
    for leaf in argument_strings(input)? {
        let raw = &input[leaf.range.clone()];
        let value = json::decoded(raw)?;
        if let Some(changed) = edit(&value)? {
            changes.push((
                leaf.range,
                serde_json::to_string(&changed).expect("string serializes"),
            ));
        }
    }
    Ok(json::splice(input, changes))
}

pub(super) fn argument_strings(input: &str) -> Result<Vec<Leaf>, Error> {
    let tree = Node::parse(input)?;
    let mut leaves = Vec::new();
    value_strings(&tree, &mut leaves);
    Ok(leaves)
}
