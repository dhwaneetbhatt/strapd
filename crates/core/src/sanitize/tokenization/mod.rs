//! Reversible redaction: numbered tokens backed by a caller-held vault.

mod restore;
mod state;
pub(crate) mod token;
mod vault;

pub use restore::{Escape, Restorer, detokenize, detokenize_chunk};
pub use state::VaultView;
pub use vault::Vault;

use super::{Categories, combined_hits, pii, spans};
use memchr::memchr_iter;
use std::borrow::Cow;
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

    fn contains(self, kind: u8) -> bool {
        match kind {
            0..8 => self.secrets.bits() & (1 << kind) != 0,
            _ => self.pii.bits() & (1 << (kind - 8)) != 0,
        }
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
        .and_then(|()| tokenize_matches(input, selection, vault));
    if result.is_err() {
        vault.rollback(checkpoint, &reservations);
    }
    result
}

fn tokenize_matches<'a>(
    input: &'a str,
    selection: Selection,
    vault: &mut Vault,
) -> Result<Cow<'a, str>, String> {
    let resolved = combined_hits(input, selection, |a, b| a.kind().cmp(&b.kind()));
    spans::try_render(input, &resolved, |span, output| {
        let kind = span.value.kind();
        token::write(
            kind,
            vault.ordinal(kind, &input[span.range.clone()])?,
            output,
        );
        Ok(())
    })
}

fn reserve_literals(
    input: &str,
    vault: &mut Vault,
    reservations: &mut Vec<Token>,
) -> Result<(), String> {
    let bytes = input.as_bytes();
    for at in memchr_iter(b'[', bytes) {
        if let Scan::Complete(token) = token::scan(&bytes[at..])
            && vault.reserve(token)?
        {
            reservations.push(token);
        }
    }
    Ok(())
}
