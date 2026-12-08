//! Reversible redaction: numbered tokens backed by a caller-held vault.

mod known;
mod restore;
mod state;
pub(crate) mod token;
mod vault;

pub use restore::{Escape, Restorer, detokenize, detokenize_chunk, try_detokenize_into};
pub use state::VaultView;
pub use vault::Vault;

use super::{Categories, collect_hits, pii, resolve_combined, spans};
use known::{MIN_LENGTH, Matcher};
use memchr::memchr_iter;
use std::{borrow::Cow, collections::HashSet, ops::Range};
use token::{Scan, Token};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Selection {
    pub secrets: Categories,
    pub pii: pii::Categories,
}

impl Selection {
    pub const ALL: Self = Self {
        secrets: Categories::ALL,
        pii: pii::Categories::ALL,
    };

    fn bits(self) -> u16 {
        u16::from(self.secrets.bits()) | (u16::from(self.pii.bits()) << 8)
    }

    fn contains(self, kind: u8) -> bool {
        self.bits() & (1 << kind) != 0
    }
}

/// Replace selected secrets and PII with vault tokens. Values already in the
/// vault keep their token; literal tokens in the input are never reissued.
/// If the vault reaches its capacity, return an error and leave it unchanged.
pub fn tokenize<'a>(
    input: &'a str,
    selection: Selection,
    vault: &mut Vault,
) -> Result<Cow<'a, str>, String> {
    let checkpoint = vault.checkpoint();
    let mut reservations = Vec::new();
    let result = reserve_literals(input, vault, &mut reservations)
        .and_then(|literals| tokenize_matches(input, selection, vault, &literals));
    if result.is_err() {
        vault.rollback(checkpoint, &reservations);
    }
    result
}

fn tokenize_matches<'a>(
    input: &'a str,
    selection: Selection,
    vault: &mut Vault,
    literals: &[Range<usize>],
) -> Result<Cow<'a, str>, String> {
    let detected = collect_hits(input, selection);
    let mut matches = Vec::with_capacity(detected.len());
    for hit in detected {
        known::push_visible(&mut matches, hit.range, hit.value.kind(), literals);
    }
    let explicit: HashSet<_> = matches.iter().map(match_key).collect();
    let mut searched = HashSet::new();
    let mut inferred = Vec::new();
    collect_new_values(&matches, input, vault, &mut searched)?.extend_matches(
        input,
        selection,
        literals,
        &mut inferred,
    );
    vault
        .matcher()?
        .extend_matches(input, selection, literals, &mut inferred);

    let resolved = loop {
        matches.extend(
            inferred
                .drain(..)
                .filter(|hit| !explicit.contains(&match_key(hit))),
        );
        let resolved = resolve_combined(matches.clone(), u8::cmp, |kind| *kind);
        // Overlap can expand a detector hit. Match the full value that will be issued.
        collect_new_values(&resolved, input, vault, &mut searched)?.extend_matches(
            input,
            selection,
            literals,
            &mut inferred,
        );
        if inferred.is_empty() {
            break resolved;
        }
    };
    spans::try_render(input, &resolved, |span, output| {
        let kind = span.value;
        token::write(
            kind,
            vault.ordinal(kind, &input[span.range.clone()])?,
            output,
        );
        Ok(())
    })
}

fn match_key(hit: &spans::Span<u8>) -> (usize, usize, bool) {
    (hit.range.start, hit.range.end, hit.value < 8)
}

fn collect_new_values<'a>(
    spans: &[spans::Span<u8>],
    input: &'a str,
    vault: &Vault,
    searched: &mut HashSet<(&'a str, u8)>,
) -> Result<Matcher, String> {
    Matcher::build(spans.iter().filter_map(|hit| {
        let value = &input[hit.range.clone()];
        (value.len() >= MIN_LENGTH
            && !vault.contains(hit.value, value)
            && searched.insert((value, hit.value)))
        .then_some((value, hit.value))
    }))
}

impl Vault {
    /// Reserve the literal tokens in a text before tokenizing related texts.
    pub fn reserve_literal_tokens(&mut self, input: &str) -> Result<(), String> {
        let checkpoint = self.checkpoint();
        let mut reservations = Vec::new();
        for (_, token) in literal_tokens(input) {
            match self.reserve(token) {
                Ok(true) => reservations.push(token),
                Ok(false) => {}
                Err(error) => {
                    self.rollback(checkpoint, &reservations);
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

fn literal_tokens(input: &str) -> impl Iterator<Item = (usize, Token)> + '_ {
    let bytes = input.as_bytes();
    memchr_iter(b'[', bytes).filter_map(|at| match token::scan(&bytes[at..]) {
        Scan::Complete(token) => Some((at, token)),
        _ => None,
    })
}

fn reserve_literals(
    input: &str,
    vault: &mut Vault,
    reservations: &mut Vec<Token>,
) -> Result<Vec<Range<usize>>, String> {
    let mut literals = Vec::new();
    for (at, token) in literal_tokens(input) {
        literals.push(at..at + token.len);
        if vault.reserve(token)? {
            reservations.push(token);
        }
    }
    Ok(literals)
}
