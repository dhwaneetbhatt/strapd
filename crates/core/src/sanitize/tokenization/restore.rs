use super::Selection;
use super::state::VaultView;
use super::token::{self, MAX_LEN, Scan, Token};
use memchr::memchr;
use std::borrow::Cow;

/// Encoding applied to restored values; tokens themselves never need escaping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Escape {
    None,
    /// The output is the inside of a JSON string.
    Json,
}

/// Restore selected tokens in complete text. Unknown, withheld and malformed
/// tokens are left as written; text without restorable tokens stays borrowed.
pub fn detokenize<'a>(
    input: &'a str,
    vault: &VaultView<'_>,
    selection: Selection,
    escape: Escape,
) -> Cow<'a, str> {
    let bytes = input.as_bytes();
    let mut output: Option<String> = None;
    let mut copied = 0;
    let mut at = 0;
    while let Some(offset) = memchr(b'[', &bytes[at..]) {
        at += offset;
        let Scan::Complete(token) = token::scan(&bytes[at..]) else {
            at += 1;
            continue;
        };
        if let Some(value) = restorable(vault, selection, token) {
            let output = output.get_or_insert_with(|| String::with_capacity(input.len()));
            output.push_str(&input[copied..at]);
            escape_into(value, escape, output);
            copied = at + token.len;
        }
        at += token.len;
    }
    match output {
        None => Cow::Borrowed(input),
        Some(mut output) => {
            output.push_str(&input[copied..]);
            Cow::Owned(output)
        }
    }
}

/// Stateless streaming step for hosts that keep state between calls: restores
/// `carry + chunk` and returns the output plus the next carry. At end of
/// stream the host appends the final carry verbatim.
pub fn detokenize_chunk(
    carry: &str,
    chunk: &str,
    vault: &VaultView<'_>,
    selection: Selection,
    escape: Escape,
) -> (String, String) {
    let mut restorer = Restorer::new(selection, escape);
    let mut output = String::with_capacity(carry.len() + chunk.len());
    restorer.push(vault, carry, &mut output);
    restorer.push(vault, chunk, &mut output);
    (output, restorer.carry().to_owned())
}

/// Incremental restoration. Holds back at most one partial token (< 25 bytes);
/// concatenated output equals `detokenize` of the concatenated input.
pub struct Restorer {
    carry: [u8; MAX_LEN],
    len: usize,
    selection: Selection,
    escape: Escape,
}

impl Restorer {
    pub fn new(selection: Selection, escape: Escape) -> Self {
        Self {
            carry: [0; MAX_LEN],
            len: 0,
            selection,
            escape,
        }
    }

    fn carry(&self) -> &str {
        std::str::from_utf8(&self.carry[..self.len]).expect("carry is ASCII")
    }

    pub fn has_carry(&self) -> bool {
        self.len != 0
    }

    pub fn push(&mut self, vault: &VaultView<'_>, chunk: &str, output: &mut String) {
        let mut rest = chunk;
        while self.len > 0 && !rest.is_empty() {
            // Tokens are ASCII, so a non-ASCII byte resolves the carry as text.
            let byte = rest.as_bytes()[0];
            if !byte.is_ascii() {
                self.release(output);
                break;
            }
            self.carry[self.len] = byte;
            self.len += 1;
            rest = &rest[1..];
            match token::scan(&self.carry[..self.len]) {
                Scan::Incomplete => {}
                Scan::Complete(token) => {
                    let carried = std::mem::take(&mut self.len);
                    let text = std::str::from_utf8(&self.carry[..carried]).expect("ASCII");
                    self.emit(vault, token, text, output);
                }
                Scan::Invalid => self.reflow(output),
            }
        }
        self.scan(vault, rest, output);
    }

    pub fn finish(&mut self, output: &mut String) {
        self.release(output);
    }

    fn scan(&mut self, vault: &VaultView<'_>, text: &str, output: &mut String) {
        let bytes = text.as_bytes();
        let mut copied = 0;
        let mut at = 0;
        while let Some(offset) = memchr(b'[', &bytes[at..]) {
            at += offset;
            match token::scan(&bytes[at..]) {
                Scan::Complete(token) => {
                    output.push_str(&text[copied..at]);
                    self.emit(vault, token, &text[at..at + token.len], output);
                    at += token.len;
                    copied = at;
                }
                Scan::Incomplete => {
                    output.push_str(&text[copied..at]);
                    self.len = bytes.len() - at;
                    self.carry[..self.len].copy_from_slice(&bytes[at..]);
                    return;
                }
                Scan::Invalid => at += 1,
            }
        }
        output.push_str(&text[copied..]);
    }

    /// The carry stopped being a token prefix. Emit it up to the next `[`, which
    /// can only be the byte just appended, and keep that byte.
    fn reflow(&mut self, output: &mut String) {
        let keep = memchr(b'[', &self.carry[1..self.len]).map_or(self.len, |index| index + 1);
        output.push_str(std::str::from_utf8(&self.carry[..keep]).expect("ASCII"));
        self.carry.copy_within(keep..self.len, 0);
        self.len -= keep;
    }

    fn release(&mut self, output: &mut String) {
        output.push_str(std::str::from_utf8(&self.carry[..self.len]).expect("ASCII"));
        self.len = 0;
    }

    fn emit(&self, vault: &VaultView<'_>, token: Token, text: &str, output: &mut String) {
        match restorable(vault, self.selection, token) {
            Some(value) => escape_into(value, self.escape, output),
            None => output.push_str(text),
        }
    }
}

fn restorable<'v>(vault: &'v VaultView<'_>, selection: Selection, token: Token) -> Option<&'v str> {
    if selection.contains(token.kind) {
        vault.value(token.kind, token.ordinal)
    } else {
        None
    }
}

fn escape_into(value: &str, escape: Escape, output: &mut String) {
    if escape == Escape::None || !value.bytes().any(|b| b == b'"' || b == b'\\' || b < 0x20) {
        output.push_str(value);
        return;
    }
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\u{8}' => output.push_str("\\b"),
            '\u{c}' => output.push_str("\\f"),
            c if (c as u32) < 0x20 => output.push_str(&format!("\\u{:04x}", c as u32)),
            c => output.push(c),
        }
    }
}
