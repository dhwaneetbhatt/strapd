mod delta;

use super::known::{MIN_LENGTH, Matcher};
use super::state::{MAGIC, RESERVED, VaultView, read_u32};
use super::token::Token;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

#[cfg(test)]
mod tests;

const HEADER_SIZE: u64 = 120;

fn capacity_error() -> String {
    "Vault capacity exceeded".to_owned()
}

/// Token-to-value mapping for one conversation. Holds plaintext secrets.
#[derive(Clone, Default)]
pub struct Vault {
    kinds: [Kind; 14],
    lengths: StateLengths,
    matcher: Option<Arc<Matcher>>,
}

impl PartialEq for Vault {
    fn eq(&self, other: &Self) -> bool {
        self.lengths == other.lengths && self.kinds == other.kinds
    }
}

impl Eq for Vault {}

impl std::fmt::Debug for Vault {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Vault")
            .field("lengths", &self.lengths)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct StateLengths {
    slots: u32,
    reserved: u32,
    values: u32,
}

impl StateLengths {
    fn encoded_len(self) -> Result<usize, String> {
        let size = HEADER_SIZE
            + u64::from(self.slots) * 4
            + u64::from(self.reserved) * 5
            + u64::from(self.values);
        isize::try_from(size)
            .map(|size| size as usize)
            .map_err(|_| capacity_error())
    }
}

pub(super) struct Checkpoint {
    issued: [usize; 14],
    lengths: StateLengths,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Kind {
    /// Index `ordinal - 1`; `None` marks an ordinal taken by literal input text.
    values: Vec<Option<Box<str>>>,
    ordinals: HashMap<Box<str>, u32>,
    /// Literal ordinals beyond `values.len()`, skipped when issuing.
    reserved: BTreeSet<u32>,
}

impl Kind {
    fn reserve_slots(&mut self, additional: usize) -> Result<(), String> {
        // Geometric growth can exceed the platform limit even if the new slots fit.
        self.values
            .try_reserve(additional)
            .or_else(|_| self.values.try_reserve_exact(additional))
            .map_err(|_| capacity_error())
    }
}

impl Vault {
    /// State counters used to detect additions along one vault's append history.
    /// Compare revisions only between a vault and its own clones.
    pub fn revision(&self) -> (u32, u32, u32) {
        (
            self.lengths.slots,
            self.lengths.reserved,
            self.lengths.values,
        )
    }

    pub(super) fn matcher(&mut self) -> Result<&Matcher, String> {
        if self.matcher.is_none() {
            let values = self.kinds.iter().enumerate().flat_map(|(kind, entries)| {
                entries
                    .ordinals
                    .keys()
                    .map(move |value| (value.as_ref(), kind as u8))
            });
            self.matcher = Some(Arc::new(Matcher::build(values)?));
        }
        Ok(self.matcher.as_deref().expect("matcher initialized"))
    }

    pub(super) fn contains(&self, kind: u8, value: &str) -> bool {
        self.kinds[kind as usize].ordinals.contains_key(value)
    }

    pub(super) fn ordinal(&mut self, kind: u8, value: &str) -> Result<u32, String> {
        let kind = &mut self.kinds[kind as usize];
        if let Some(&ordinal) = kind.ordinals.get(value) {
            return Ok(ordinal);
        }
        let issued = as_u32(kind.values.len())?;
        let next = next_ordinal(issued, &kind.reserved)?;
        let added_slots = next - issued;
        let lengths = StateLengths {
            slots: self
                .lengths
                .slots
                .checked_add(added_slots)
                .ok_or_else(capacity_error)?,
            reserved: self.lengths.reserved - (added_slots - 1),
            values: self
                .lengths
                .values
                .checked_add(as_u32(value.len())?)
                .ok_or_else(capacity_error)?,
        };
        lengths.encoded_len()?;
        kind.reserve_slots(added_slots as usize)?;
        kind.ordinals.try_reserve(1).map_err(|_| capacity_error())?;
        for ordinal in issued + 1..next {
            kind.reserved.remove(&ordinal);
            kind.values.push(None);
        }
        kind.values.push(Some(value.into()));
        kind.ordinals.insert(value.into(), next);
        self.lengths = lengths;
        if value.len() >= MIN_LENGTH {
            self.matcher = None;
        }
        Ok(next)
    }

    pub(super) fn reserve(&mut self, token: Token) -> Result<bool, String> {
        let kind = &mut self.kinds[token.kind as usize];
        if token.ordinal as usize <= kind.values.len() || kind.reserved.contains(&token.ordinal) {
            return Ok(false);
        }
        let lengths = StateLengths {
            reserved: self
                .lengths
                .reserved
                .checked_add(1)
                .ok_or_else(capacity_error)?,
            ..self.lengths
        };
        lengths.encoded_len()?;
        kind.reserved.insert(token.ordinal);
        self.lengths = lengths;
        Ok(true)
    }

    pub(super) fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            issued: std::array::from_fn(|kind| self.kinds[kind].values.len()),
            lengths: self.lengths,
        }
    }

    pub(super) fn rollback(&mut self, checkpoint: Checkpoint, new_reservations: &[Token]) {
        for (kind, issued) in self.kinds.iter_mut().zip(checkpoint.issued) {
            for (index, slot) in kind.values.drain(issued..).enumerate() {
                match slot {
                    Some(value) => {
                        kind.ordinals.remove(value.as_ref());
                    }
                    None => {
                        kind.reserved.insert((issued + index + 1) as u32);
                    }
                }
            }
        }
        for token in new_reservations {
            self.kinds[token.kind as usize]
                .reserved
                .remove(&token.ordinal);
        }
        if self.lengths.values != checkpoint.lengths.values {
            self.matcher = None;
        }
        self.lengths = checkpoint.lengths;
    }

    /// Serialize to the opaque state layout documented in `state.rs`.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(self.lengths.encoded_len()?)
            .map_err(|_| capacity_error())?;
        bytes.extend_from_slice(MAGIC);
        for kind in &self.kinds {
            bytes.extend_from_slice(&as_u32(kind.values.len())?.to_le_bytes());
        }
        bytes.extend_from_slice(&self.lengths.reserved.to_le_bytes());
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
                    .checked_add(as_u32(length)?)
                    .ok_or_else(capacity_error)?;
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
        Ok(bytes)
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
            let entries = &mut vault.kinds[kind];
            entries
                .values
                .try_reserve_exact(count as usize)
                .map_err(|_| capacity_error())?;
            for ordinal in 1..=count {
                let slot = view.slot_end(kind as u8, ordinal).ok_or_else(invalid)?;
                if slot < previous {
                    return Err(invalid());
                }
                let value = if slot == previous {
                    None
                } else {
                    let value = view.value(kind as u8, ordinal).ok_or_else(invalid)?;
                    entries
                        .ordinals
                        .try_reserve(1)
                        .map_err(|_| capacity_error())?;
                    if entries.ordinals.insert(value.into(), ordinal).is_some() {
                        return Err(invalid());
                    }
                    Some(value.into())
                };
                entries.values.push(value);
                previous = slot;
            }
        }
        if previous != view.values_len() {
            return Err(invalid());
        }
        vault.lengths = StateLengths {
            slots: counts.into_iter().sum(), // VaultView already checked the sum.
            reserved,
            values: u32::try_from(previous).map_err(|_| invalid())?,
        };
        Ok(vault)
    }
}

fn next_ordinal(issued: u32, reserved: &BTreeSet<u32>) -> Result<u32, String> {
    let mut next = issued.checked_add(1).ok_or_else(capacity_error)?;
    while reserved.contains(&next) {
        next = next.checked_add(1).ok_or_else(capacity_error)?;
    }
    Ok(next)
}

fn as_u32(length: usize) -> Result<u32, String> {
    u32::try_from(length).map_err(|_| capacity_error())
}
