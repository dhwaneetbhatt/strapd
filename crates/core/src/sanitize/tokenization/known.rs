use std::{collections::BTreeMap, ops::Range};

use aho_corasick::AhoCorasick;

use super::{Selection, spans::Span};

pub(super) const MIN_LENGTH: usize = 8;

pub(super) struct Matcher {
    automaton: Option<AhoCorasick>,
    kinds: Vec<u16>,
}

impl Matcher {
    pub(super) fn build<'a>(
        values: impl IntoIterator<Item = (&'a str, u8)>,
    ) -> Result<Self, String> {
        let mut patterns = BTreeMap::new();
        for (value, kind) in values {
            if value.len() >= MIN_LENGTH {
                *patterns.entry(value).or_insert(0) |= 1u16 << kind;
            }
        }
        let (patterns, kinds): (Vec<_>, Vec<_>) = patterns.into_iter().unzip();
        let automaton = if patterns.is_empty() {
            None
        } else {
            Some(AhoCorasick::new(patterns).map_err(|_| "Vault matcher capacity exceeded")?)
        };
        Ok(Self { automaton, kinds })
    }

    pub(super) fn extend_matches(
        &self,
        input: &str,
        selection: Selection,
        literals: &[Range<usize>],
        matches: &mut Vec<Span<u8>>,
    ) {
        let Some(automaton) = &self.automaton else {
            return;
        };
        let selected = selection.bits();
        for found in automaton.find_overlapping_iter(input) {
            let range = found.range();
            let kinds = self.kinds[found.pattern().as_usize()] & selected;
            if kinds != 0
                && !input[..range.start]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric)
                && !input[range.end..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphanumeric)
            {
                push_visible(matches, range, kinds.trailing_zeros() as u8, literals);
            }
        }
    }
}

pub(super) fn push_visible(
    matches: &mut Vec<Span<u8>>,
    range: Range<usize>,
    kind: u8,
    literals: &[Range<usize>],
) {
    let first = literals.partition_point(|literal| literal.end <= range.start);
    let mut start = range.start;
    for literal in &literals[first..] {
        if literal.start >= range.end {
            break;
        }
        if start < literal.start {
            matches.push(Span {
                range: start..literal.start,
                value: kind,
            });
        }
        start = literal.end;
    }
    if start < range.end {
        matches.push(Span {
            range: start..range.end,
            value: kind,
        });
    }
}
