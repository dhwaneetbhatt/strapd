//! Token grammar: `[` NAME `_` ORDINAL `]`, ORDINAL in 1..=u32::MAX without leading zeros.

use super::super::{Category as Secret, pii::Category as Pii};

/// Fourteen token kinds; secrets precede PII so overlap ties favour secrets.
pub(crate) const NAMES: [&str; 14] = [
    "API_KEY",
    "AUTH",
    "COOKIE",
    "DATABASE",
    "CRYPTO_KEY",
    "PASSWORD",
    "TOKEN",
    "SIGNED_URL",
    "IP_ADDRESS",
    "EMAIL",
    "PHONE_NUMBER",
    "PAYMENT_CARD",
    "AADHAAR",
    "PAN",
];

/// `[PHONE_NUMBER_4294967295]`, the longest token, is 25 bytes.
pub(crate) const MAX_LEN: usize = 25;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Token {
    pub kind: u8,
    pub ordinal: u32,
    pub len: usize,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Scan {
    Complete(Token),
    /// The bytes are a proper prefix of at least one valid token.
    Incomplete,
    Invalid,
}

pub(crate) fn secret_kind(category: Secret) -> u8 {
    (category as u8).trailing_zeros() as u8
}

pub(crate) fn pii_kind(category: Pii) -> u8 {
    8 + (category as u8).trailing_zeros() as u8
}

pub(crate) fn is_token(bytes: &[u8]) -> bool {
    matches!(scan(bytes), Scan::Complete(token) if token.len == bytes.len())
}

/// Classify the token starting at `bytes[0]`. Never reads past `MAX_LEN` bytes.
pub(crate) fn scan(bytes: &[u8]) -> Scan {
    if bytes.first() != Some(&b'[') {
        return Scan::Invalid;
    }
    let rest = &bytes[1..];
    // Dispatching on the first letter limits the candidate names, which keeps
    // bracket-heavy restore fast.
    let candidates: &[u8] = match rest.first() {
        None => return Scan::Incomplete,
        Some(b'A') => &[0, 1, 12],
        Some(b'C') => &[2, 4],
        Some(b'D') => &[3],
        Some(b'P') => &[5, 10, 11, 13],
        Some(b'T') => &[6],
        Some(b'S') => &[7],
        Some(b'I') => &[8],
        Some(b'E') => &[9],
        Some(_) => return Scan::Invalid,
    };
    let mut incomplete = false;
    for &kind in candidates {
        let name = NAMES[kind as usize].as_bytes();
        let shared = rest.len().min(name.len());
        if rest[..shared] != name[..shared] {
            continue;
        }
        if rest.len() <= name.len() {
            incomplete = true;
            continue;
        }
        match ordinal(&rest[name.len()..]) {
            Scan::Complete(Token { ordinal, len, .. }) => {
                return Scan::Complete(Token {
                    kind,
                    ordinal,
                    len: 1 + name.len() + len,
                });
            }
            Scan::Incomplete => incomplete = true,
            Scan::Invalid => {}
        }
    }
    if incomplete {
        Scan::Incomplete
    } else {
        Scan::Invalid
    }
}

/// Parse `_` ORDINAL `]`; the returned length covers those bytes.
fn ordinal(bytes: &[u8]) -> Scan {
    if bytes[0] != b'_' {
        return Scan::Invalid;
    }
    let mut value: u64 = 0;
    for (index, &byte) in bytes.iter().enumerate().skip(1) {
        match byte {
            b'0' if index == 1 => return Scan::Invalid,
            b'0'..=b'9' => {
                value = value * 10 + u64::from(byte - b'0');
                if value > u64::from(u32::MAX) {
                    return Scan::Invalid;
                }
            }
            b']' if index > 1 => {
                return Scan::Complete(Token {
                    kind: 0,
                    ordinal: value as u32,
                    len: index + 1,
                });
            }
            _ => return Scan::Invalid,
        }
    }
    Scan::Incomplete
}

pub(crate) fn write(kind: u8, ordinal: u32, output: &mut String) {
    output.push('[');
    output.push_str(NAMES[kind as usize]);
    output.push('_');
    output.push_str(&ordinal.to_string());
    output.push(']');
}
