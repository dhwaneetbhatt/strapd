use super::Selection;
use super::state::VaultView;
use super::token::{self, MAX_LEN, Scan, Token};
use memchr::memchr;
use std::{borrow::Cow, fmt};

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
    let mut output = String::new();
    if try_detokenize_into(input, vault, selection, escape, &mut output)
        .expect("writing to a String is infallible")
    {
        Cow::Owned(output)
    } else {
        Cow::Borrowed(input)
    }
}

/// Write restored text into a fallible sink. When there are no restorable
/// tokens, return false and leave the sink untouched.
/// A sink error can leave partial output.
pub fn try_detokenize_into(
    input: &str,
    vault: &VaultView<'_>,
    selection: Selection,
    escape: Escape,
    output: &mut impl fmt::Write,
) -> Result<bool, fmt::Error> {
    let bytes = input.as_bytes();
    let mut copied = 0;
    let mut at = 0;
    while let Some(offset) = memchr(b'[', &bytes[at..]) {
        at += offset;
        let Scan::Complete(token) = token::scan(&bytes[at..]) else {
            at += 1;
            continue;
        };
        if let Some(value) = restorable(vault, selection, token) {
            output.write_str(&input[copied..at])?;
            escape_into(value, escape, output)?;
            copied = at + token.len;
        }
        at += token.len;
    }
    if copied != 0 {
        output.write_str(&input[copied..])?;
    }
    Ok(copied != 0)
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
        self.try_push(vault, chunk, output)
            .expect("writing to a String is infallible");
    }

    /// Restore the next chunk into a sink that can reject output.
    /// If the sink fails, discard the partial output and this restorer.
    pub fn try_push(
        &mut self,
        vault: &VaultView<'_>,
        chunk: &str,
        output: &mut impl fmt::Write,
    ) -> fmt::Result {
        let mut rest = chunk;
        while self.len > 0 && !rest.is_empty() {
            // Tokens are ASCII, so a non-ASCII byte resolves the carry as text.
            let byte = rest.as_bytes()[0];
            if !byte.is_ascii() {
                self.try_finish(output)?;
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
                    self.emit(vault, token, text, output)?;
                }
                Scan::Invalid => self.reflow(output)?,
            }
        }
        self.scan(vault, rest, output)
    }

    pub fn finish(&mut self, output: &mut String) {
        self.try_finish(output)
            .expect("writing to a String is infallible");
    }

    /// Write any remaining partial token before closing a fallible sink.
    pub fn try_finish(&mut self, output: &mut impl fmt::Write) -> fmt::Result {
        output.write_str(self.carry())?;
        self.len = 0;
        Ok(())
    }

    fn scan(
        &mut self,
        vault: &VaultView<'_>,
        text: &str,
        output: &mut impl fmt::Write,
    ) -> fmt::Result {
        let bytes = text.as_bytes();
        let mut copied = 0;
        let mut at = 0;
        while let Some(offset) = memchr(b'[', &bytes[at..]) {
            at += offset;
            match token::scan(&bytes[at..]) {
                Scan::Complete(token) => {
                    output.write_str(&text[copied..at])?;
                    self.emit(vault, token, &text[at..at + token.len], output)?;
                    at += token.len;
                    copied = at;
                }
                Scan::Incomplete => {
                    output.write_str(&text[copied..at])?;
                    self.len = bytes.len() - at;
                    self.carry[..self.len].copy_from_slice(&bytes[at..]);
                    return Ok(());
                }
                Scan::Invalid => at += 1,
            }
        }
        output.write_str(&text[copied..])
    }

    /// The carry stopped being a token prefix. Emit it up to the next `[`, which
    /// can only be the byte just appended, and keep that byte.
    fn reflow(&mut self, output: &mut impl fmt::Write) -> fmt::Result {
        let keep = memchr(b'[', &self.carry[1..self.len]).map_or(self.len, |index| index + 1);
        let result = output.write_str(std::str::from_utf8(&self.carry[..keep]).expect("ASCII"));
        self.carry.copy_within(keep..self.len, 0);
        self.len -= keep;
        result
    }

    fn emit(
        &self,
        vault: &VaultView<'_>,
        token: Token,
        text: &str,
        output: &mut impl fmt::Write,
    ) -> fmt::Result {
        match restorable(vault, self.selection, token) {
            Some(value) => escape_into(value, self.escape, output),
            None => output.write_str(text),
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

fn escape_into(value: &str, escape: Escape, output: &mut impl fmt::Write) -> fmt::Result {
    if escape == Escape::None || !value.bytes().any(|b| b == b'"' || b == b'\\' || b < 0x20) {
        return output.write_str(value);
    }
    for character in value.chars() {
        match character {
            '"' => output.write_str("\\\""),
            '\\' => output.write_str("\\\\"),
            '\n' => output.write_str("\\n"),
            '\r' => output.write_str("\\r"),
            '\t' => output.write_str("\\t"),
            '\u{8}' => output.write_str("\\b"),
            '\u{c}' => output.write_str("\\f"),
            c if (c as u32) < 0x20 => write!(output, "\\u{:04x}", c as u32),
            c => output.write_char(c),
        }?;
    }
    Ok(())
}
