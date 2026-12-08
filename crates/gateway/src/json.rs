use std::borrow::Cow;
use std::ops::Range;

use memchr::memchr2;
use serde_json::value::RawValue;

pub type Error = &'static str;
pub(super) const MAX_DEPTH: usize = 128;
const INVALID: Error = "malformed JSON";

pub struct Node {
    pub range: Range<usize>,
    pub kind: Kind,
}

pub enum Kind {
    String,
    Object(Vec<(Range<usize>, Node)>),
    Array(Vec<Node>),
    Scalar,
}

impl Node {
    pub fn parse(input: &str) -> Result<Self, Error> {
        let mut scanner = Scanner { input, at: 0 };
        let root = scanner.value(0)?;
        if scanner.peek() != 0 || scanner.at != input.len() {
            return Err(INVALID);
        }
        Ok(root)
    }
}

pub fn decoded(raw: &str) -> Result<Cow<'_, str>, Error> {
    let text = &raw[1..raw.len() - 1];
    if memchr::memchr(b'\\', text.as_bytes()).is_none() {
        Ok(Cow::Borrowed(text))
    } else {
        serde_json::from_str(raw)
            .map(Cow::Owned)
            .map_err(|_| INVALID)
    }
}

struct Scanner<'a> {
    input: &'a str,
    at: usize,
}

impl Scanner<'_> {
    fn peek(&mut self) -> u8 {
        let bytes = self.input.as_bytes();
        while matches!(bytes.get(self.at), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
        bytes.get(self.at).copied().unwrap_or_default()
    }

    fn take(&mut self, expected: u8) -> Result<(), Error> {
        if self.peek() != expected {
            return Err(INVALID);
        }
        self.at += 1;
        Ok(())
    }

    fn value(&mut self, depth: usize) -> Result<Node, Error> {
        let first = self.peek();
        if depth == MAX_DEPTH && matches!(first, b'{' | b'[') {
            return Err(INVALID);
        }
        let start = self.at;
        let kind = match first {
            b'"' => {
                self.string()?;
                Kind::String
            }
            b'{' => Kind::Object(self.list(b'}', |scanner| {
                let key = scanner.string()?;
                scanner.take(b':')?;
                Ok((key, scanner.value(depth + 1)?))
            })?),
            b'[' => Kind::Array(self.list(b']', |scanner| scanner.value(depth + 1))?),
            _ => {
                while self.input.as_bytes().get(self.at).is_some_and(|byte| {
                    !matches!(byte, b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n')
                }) {
                    self.at += 1;
                }
                serde_json::from_str::<&RawValue>(&self.input[start..self.at])
                    .map_err(|_| INVALID)?;
                Kind::Scalar
            }
        };
        Ok(Node {
            range: start..self.at,
            kind,
        })
    }

    fn list<T>(
        &mut self,
        end: u8,
        mut entry: impl FnMut(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        self.at += 1;
        let mut items = Vec::new();
        if self.peek() != end {
            loop {
                items.push(entry(self)?);
                if self.peek() == end {
                    break;
                }
                self.take(b',')?;
            }
        }
        self.at += 1;
        Ok(items)
    }

    fn string(&mut self) -> Result<Range<usize>, Error> {
        self.peek();
        let start = self.at;
        self.take(b'"')?;
        let mut escaped = false;
        loop {
            let rest = self.input.as_bytes().get(self.at..).ok_or(INVALID)?;
            let delimiter = memchr2(b'"', b'\\', rest).ok_or(INVALID)?;
            if has_control(&rest[..delimiter]) {
                return Err(INVALID);
            }
            self.at += delimiter + 1;
            if rest[delimiter] == b'"' {
                let range = start..self.at;
                if escaped {
                    serde_json::from_str::<String>(&self.input[range.clone()])
                        .map_err(|_| INVALID)?;
                }
                return Ok(range);
            }
            escaped = true;
            self.at += 1;
        }
    }
}

fn has_control(bytes: &[u8]) -> bool {
    let (words, tail) = bytes.as_chunks::<8>();
    words.iter().any(|word| {
        let lanes = u64::from_ne_bytes(*word);
        (lanes.wrapping_sub(0x2020_2020_2020_2020) & !lanes & 0x8080_8080_8080_8080) != 0
    }) || tail.iter().any(|byte| *byte < 0x20)
}

impl Node {
    pub fn object(&self) -> Result<&[(Range<usize>, Node)], Error> {
        match &self.kind {
            Kind::Object(fields) => Ok(fields),
            _ => Err("expected JSON object"),
        }
    }

    pub fn string<'a>(&self, input: &'a str) -> Result<Cow<'a, str>, Error> {
        match self.kind {
            Kind::String => decoded(&input[self.range.clone()]),
            _ => Err("expected JSON string"),
        }
    }

    pub fn field<'a>(&'a self, input: &str, name: &str) -> Result<Option<&'a Node>, Error> {
        let mut result = None;
        for (key, value) in self.object()? {
            if decoded(&input[key.clone()])? == name {
                if result.is_some() {
                    return Err("duplicate field in provider JSON");
                }
                result = Some(value);
            }
        }
        Ok(result)
    }
}

pub fn splice<'a>(
    input: &'a str,
    edits: impl IntoIterator<Item = (Range<usize>, String)>,
) -> Cow<'a, str> {
    let mut output = None;
    let mut copied = 0;
    for (range, replacement) in edits {
        let output = output.get_or_insert_with(|| String::with_capacity(input.len()));
        output.push_str(&input[copied..range.start]);
        output.push_str(&replacement);
        copied = range.end;
    }
    if let Some(mut output) = output {
        output.push_str(&input[copied..]);
        Cow::Owned(output)
    } else {
        Cow::Borrowed(input)
    }
}
