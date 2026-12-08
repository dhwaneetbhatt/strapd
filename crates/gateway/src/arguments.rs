use std::fmt;

use strapd_core::sanitize::{Escape, Restorer, Selection, VaultView};

pub enum Error {
    Depth,
    Output,
}

impl From<fmt::Error> for Error {
    fn from(_: fmt::Error) -> Self {
        Self::Output
    }
}

#[derive(Clone, Copy)]
enum Container {
    Object,
    Other,
}

pub struct Arguments {
    containers: Vec<Container>,
    expecting_key: bool,
    string: Option<bool>,
    escape: String,
    restorer: Restorer,
}

impl Default for Arguments {
    fn default() -> Self {
        Self {
            containers: Vec::new(),
            expecting_key: false,
            string: None,
            escape: String::new(),
            restorer: Restorer::new(Selection::ALL, Escape::Json),
        }
    }
}

impl Arguments {
    pub fn push(
        &mut self,
        input: &str,
        vault: &VaultView<'_>,
        output: &mut impl fmt::Write,
    ) -> Result<(), Error> {
        let mut cursor = 0;
        while cursor < input.len() {
            let remaining = &input[cursor..];
            if let Some(is_key) = self.string {
                if !self.escape.is_empty() {
                    let byte = remaining.chars().next().expect("input remains");
                    self.escape.push(byte);
                    cursor += byte.len_utf8();
                    if !self.escape.starts_with("\\u") || self.escape.len() >= 6 {
                        self.emit_escape(is_key, vault, output)?;
                    }
                    continue;
                }
                let delimiter =
                    memchr::memchr2(b'"', b'\\', remaining.as_bytes()).unwrap_or(remaining.len());
                let text = &remaining[..delimiter];
                if is_key {
                    output.write_str(text)?;
                } else {
                    self.restorer.try_push(vault, text, output)?;
                }
                cursor += delimiter;
                match remaining.as_bytes().get(delimiter) {
                    Some(b'"') => {
                        self.restorer.try_finish(output)?;
                        output.write_char('"')?;
                        self.string = None;
                        self.expecting_key = false;
                        cursor += 1;
                    }
                    Some(b'\\') => {
                        self.escape.push('\\');
                        cursor += 1;
                    }
                    _ => {}
                }
            } else {
                let character = remaining.chars().next().expect("input remains");
                match character {
                    '"' => self.string = Some(self.expecting_key),
                    '{' | '[' => {
                        if self.containers.len() == crate::json::MAX_DEPTH {
                            return Err(Error::Depth);
                        }
                        self.expecting_key = character == '{';
                        self.containers.push(if self.expecting_key {
                            Container::Object
                        } else {
                            Container::Other
                        });
                    }
                    '}' | ']' => {
                        self.containers.pop();
                        self.expecting_key = false;
                    }
                    ',' => {
                        self.expecting_key =
                            matches!(self.containers.last(), Some(Container::Object))
                    }
                    ':' => self.expecting_key = false,
                    _ => {}
                }
                output.write_char(character)?;
                cursor += character.len_utf8();
            }
        }
        Ok(())
    }

    pub fn finish(&mut self, output: &mut impl fmt::Write) -> fmt::Result {
        self.restorer.try_finish(output)?;
        output.write_str(&std::mem::take(&mut self.escape))
    }

    fn emit_escape(
        &mut self,
        is_key: bool,
        vault: &VaultView<'_>,
        output: &mut impl fmt::Write,
    ) -> fmt::Result {
        let ascii = self
            .escape
            .strip_prefix("\\u")
            .and_then(|code| u8::from_str_radix(code, 16).ok())
            .filter(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'[' | b']' | b'_'));
        if let Some(ascii) =
            ascii.filter(|&byte| !is_key && (byte == b'[' || self.restorer.has_carry()))
        {
            let bytes = [ascii];
            let text = std::str::from_utf8(&bytes).expect("ASCII token syntax");
            self.restorer.try_push(vault, text, output)?;
        } else {
            self.restorer.try_finish(output)?;
            output.write_str(&self.escape)?;
        }
        self.escape.clear();
        Ok(())
    }
}
