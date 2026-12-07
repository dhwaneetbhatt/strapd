use super::state::{MAGIC, RESERVED, VaultView, read_u32};
use super::token::Token;
use std::collections::{BTreeSet, HashMap};

/// Token-to-value mapping for one conversation. Holds plaintext secrets.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Vault {
    kinds: [Kind; 14],
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Kind {
    /// Index `ordinal - 1`; `None` marks an ordinal taken by literal input text.
    values: Vec<Option<Box<str>>>,
    ordinals: HashMap<Box<str>, u32>,
    /// Literal ordinals beyond `values.len()`, skipped when issuing.
    reserved: BTreeSet<u32>,
}

impl Vault {
    pub(super) fn ordinal(&mut self, kind: u8, value: &str) -> u32 {
        let kind = &mut self.kinds[kind as usize];
        if let Some(&ordinal) = kind.ordinals.get(value) {
            return ordinal;
        }
        loop {
            let next = u32::try_from(kind.values.len() + 1).expect("vault exceeds 4 GiB");
            if kind.reserved.remove(&next) {
                kind.values.push(None);
                continue;
            }
            kind.values.push(Some(value.into()));
            kind.ordinals.insert(value.into(), next);
            return next;
        }
    }

    pub(super) fn reserve(&mut self, token: Token) {
        let kind = &mut self.kinds[token.kind as usize];
        if token.ordinal as usize > kind.values.len() {
            kind.reserved.insert(token.ordinal);
        }
    }

    /// Serialize to the opaque state layout documented in `state.rs`.
    /// Panics only if the accumulation overflows 32-bit lengths.
    pub fn to_bytes(&self) -> Vec<u8> {
        let slots: usize = self.kinds.iter().map(|kind| kind.values.len()).sum();
        let reserved: usize = self.kinds.iter().map(|kind| kind.reserved.len()).sum();
        let mut bytes = Vec::with_capacity(120 + reserved * 5 + slots * 4);
        bytes.extend_from_slice(MAGIC);
        for kind in &self.kinds {
            bytes.extend_from_slice(&as_u32(kind.values.len()).to_le_bytes());
        }
        bytes.extend_from_slice(&as_u32(reserved).to_le_bytes());
        for (index, kind) in self.kinds.iter().enumerate() {
            for &ordinal in &kind.reserved {
                bytes.push(index as u8);
                bytes.extend_from_slice(&ordinal.to_le_bytes());
            }
        }
        let kind_ends = bytes.len();
        bytes.resize(kind_ends + 14 * 4, 0);
        let mut end = 0u32;
        for (index, kind) in self.kinds.iter().enumerate() {
            for value in &kind.values {
                let length = value.as_deref().map_or(0, str::len);
                end = end
                    .checked_add(as_u32(length))
                    .expect("vault exceeds 4 GiB");
                bytes.extend_from_slice(&end.to_le_bytes());
            }
            let at = kind_ends + index * 4;
            bytes[at..at + 4].copy_from_slice(&end.to_le_bytes());
        }
        for value in self
            .kinds
            .iter()
            .flat_map(|kind| kind.values.iter().flatten())
        {
            bytes.extend_from_slice(value.as_bytes());
        }
        bytes
    }

    /// Fully validate and load state; errors name no values.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let invalid = || "Vault state is invalid".to_string();
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        let view = VaultView::new(bytes)?;
        let mut vault = Self::default();
        let mut counts = [0u32; 14];
        for (kind, count) in counts.iter_mut().enumerate() {
            *count = read_u32(bytes, 4 + kind * 4).ok_or_else(invalid)?;
        }
        let mut at = RESERVED;
        let reserved = read_u32(bytes, at).ok_or_else(invalid)?;
        at += 4;
        for _ in 0..reserved {
            let kind = *bytes.get(at).ok_or_else(invalid)? as usize;
            let ordinal = read_u32(bytes, at + 1).ok_or_else(invalid)?;
            at += 5;
            if kind >= 14 || ordinal <= counts[kind] || !vault.kinds[kind].reserved.insert(ordinal)
            {
                return Err(invalid());
            }
        }
        let mut previous = 0usize;
        for (kind, &count) in counts.iter().enumerate() {
            for ordinal in 1..=count {
                let slot = view.slot_end(kind as u8, ordinal).ok_or_else(invalid)?;
                if slot < previous {
                    return Err(invalid());
                }
                let value = if slot == previous {
                    None
                } else {
                    let value = view.value(kind as u8, ordinal).ok_or_else(invalid)?;
                    if vault.kinds[kind]
                        .ordinals
                        .insert(value.into(), ordinal)
                        .is_some()
                    {
                        return Err(invalid());
                    }
                    Some(value.into())
                };
                vault.kinds[kind].values.push(value);
                previous = slot;
            }
        }
        if previous != view.values_len() {
            return Err(invalid());
        }
        Ok(vault)
    }
}

fn as_u32(length: usize) -> u32 {
    u32::try_from(length).expect("vault exceeds 4 GiB")
}
