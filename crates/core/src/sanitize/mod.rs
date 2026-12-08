//! Deterministic local redaction of recognizable secret values in developer text.
//!
//! Matching uses finite grammars and labels, not entropy or credential verification.
//! Categories can overlap: a provider key inside an authorization header is still
//! an API key when only API keys are selected.

mod connections;
mod fields;
mod keys;
pub mod pii;
mod providers;
mod spans;
mod syntax;
pub mod tokenization;

pub use tokenization::{
    Escape, Restorer, Selection, Vault, VaultView, detokenize, detokenize_chunk, tokenize,
    try_detokenize_into,
};

use std::borrow::Cow;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Category {
    ApiKeys = 1,
    Auth = 2,
    Cookies = 4,
    Databases = 8,
    CryptoKeys = 16,
    Passwords = 32,
    Tokens = 64,
    SignedUrls = 128,
}

impl Category {
    fn placeholder(self) -> &'static str {
        match self {
            Self::ApiKeys => "[REDACTED_API_KEY]",
            Self::Auth => "[REDACTED_AUTH]",
            Self::Cookies => "[REDACTED_COOKIE]",
            Self::Databases => "[REDACTED_DATABASE]",
            Self::CryptoKeys => "[REDACTED_CRYPTO_KEY]",
            Self::Passwords => "[REDACTED_PASSWORD]",
            Self::Tokens => "[REDACTED_TOKEN]",
            Self::SignedUrls => "[REDACTED_SIGNED_URL]",
        }
    }
}

/// Explicit category selection. `NONE` is identity; callers decide their defaults.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Categories(u8);

impl Categories {
    pub const ALL: Self = Self(u8::MAX);
    pub const NONE: Self = Self(0);

    pub const fn only(category: Category) -> Self {
        Self(category as u8)
    }

    pub const fn with(self, category: Category) -> Self {
        Self(self.0 | category as u8)
    }

    pub const fn contains(self, category: Category) -> bool {
        self.0 & category as u8 != 0
    }

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }
}

/// A secret match. `quoted` marks an unquoted JSON member whose mask adds quotes.
#[derive(Clone, Copy)]
pub(crate) struct Hit {
    pub category: Category,
    pub quoted: bool,
}

impl Hit {
    fn mask(self) -> &'static str {
        if self.quoted {
            "\"[REDACTED_CRYPTO_KEY]\""
        } else {
            self.category.placeholder()
        }
    }
}

struct Matches<'a> {
    input: &'a str,
    hits: Vec<spans::Span<Hit>>,
}

impl<'a> Matches<'a> {
    fn add(&mut self, range: Range<usize>, category: Category) {
        self.push(
            range,
            Hit {
                category,
                quoted: false,
            },
        );
    }

    fn add_quoted(&mut self, range: Range<usize>, category: Category) {
        self.push(
            range,
            Hit {
                category,
                quoted: true,
            },
        );
    }

    fn push(&mut self, range: Range<usize>, hit: Hit) {
        if range.is_empty()
            || self
                .input
                .get(range.clone())
                .is_none_or(syntax::placeholder)
        {
            return;
        }
        self.hits.push(spans::Span { range, value: hit });
    }

    fn render(self) -> Cow<'a, str> {
        let resolved = spans::resolve(self.hits, |a, b| a.mask().cmp(b.mask()));
        spans::render(self.input, &resolved, |span, output| {
            output.push_str(span.value.mask())
        })
    }
}

/// Replace recognizable selected secrets, preserving original text outside them.
/// Clean input is returned borrowed. There are no network calls or hidden defaults.
pub fn secrets(input: &str, categories: Categories) -> Cow<'_, str> {
    if input.is_empty() || categories == Categories::NONE {
        return Cow::Borrowed(input);
    }
    scan(input, categories).render()
}

/// Mask all recognized secrets and PII against the original text.
pub fn all(input: &str) -> Cow<'_, str> {
    let resolved = combined_hits(input, Selection::ALL, |a, b| match (a, b) {
        (CombinedHit::Secret(a), CombinedHit::Secret(b)) => a.mask().cmp(b.mask()),
        _ => a.kind().cmp(&b.kind()),
    });
    spans::render(input, &resolved, |span, output| {
        let mask = match span.value {
            CombinedHit::Secret(hit) => hit.mask(),
            CombinedHit::Pii(category) => category.placeholder(),
        };
        output.push_str(mask);
    })
}

enum CombinedHit {
    Secret(Hit),
    Pii(pii::Category),
}

impl CombinedHit {
    fn kind(&self) -> u8 {
        match self {
            Self::Secret(hit) => tokenization::token::secret_kind(hit.category),
            Self::Pii(category) => tokenization::token::pii_kind(*category),
        }
    }
}

fn combined_hits(
    input: &str,
    selection: Selection,
    tie: impl Fn(&CombinedHit, &CombinedHit) -> std::cmp::Ordering,
) -> Vec<spans::Span<CombinedHit>> {
    resolve_combined(collect_hits(input, selection), tie, CombinedHit::kind)
}

fn collect_hits(input: &str, selection: Selection) -> Vec<spans::Span<CombinedHit>> {
    let mut found: Vec<_> = hits(input, selection.secrets)
        .into_iter()
        .map(|hit| spans::Span {
            range: hit.range,
            value: CombinedHit::Secret(hit.value),
        })
        .collect();
    found.extend(
        pii::hits(input, selection.pii)
            .into_iter()
            .map(|hit| spans::Span {
                range: hit.range,
                value: CombinedHit::Pii(hit.value),
            }),
    );
    found
}

fn resolve_combined<T>(
    hits: Vec<spans::Span<T>>,
    tie: impl Fn(&T, &T) -> std::cmp::Ordering,
    kind: impl Fn(&T) -> u8,
) -> Vec<spans::Span<T>> {
    spans::resolve_with(hits, tie, |current, overlapping| {
        if kind(current) >= 8 && kind(&overlapping) < 8 {
            *current = overlapping;
        }
    })
}

/// Unresolved secret matches, shared by masking and tokenization.
pub(crate) fn hits(input: &str, categories: Categories) -> Vec<spans::Span<Hit>> {
    if input.is_empty() || categories == Categories::NONE {
        return Vec::new();
    }
    scan(input, categories).hits
}

fn scan(input: &str, categories: Categories) -> Matches<'_> {
    let mut matches = Matches {
        input,
        hits: Vec::new(),
    };
    let field_categories =
        Categories::ALL.bits() & !(Category::Databases as u8 | Category::SignedUrls as u8);
    if categories.bits() & field_categories != 0 {
        fields::scan(&mut matches, categories);
    }
    if categories.contains(Category::ApiKeys)
        || categories.contains(Category::Tokens)
        || categories.contains(Category::CryptoKeys)
    {
        providers::scan(&mut matches, categories);
    }
    if categories.contains(Category::Databases) || categories.contains(Category::SignedUrls) {
        connections::scan(&mut matches, categories);
    }
    if categories.contains(Category::CryptoKeys) {
        keys::scan(&mut matches);
    }
    matches
}
