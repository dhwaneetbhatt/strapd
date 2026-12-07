//! Opaque vault state: readable in place, so restoring never parses the vault.
//!
//! Little-endian layout:
//!   magic      4 bytes   b"SVT\x01"
//!   counts     14 x u32  issued ordinals per kind, holes included
//!   reserved   u32 n, then n x (u8 kind, u32 ordinal) beyond `counts`
//!   kind ends  14 x u32 cumulative value end offsets per kind
//!   ends       sum(counts) x u32 cumulative value end offsets; a hole repeats the previous end
//!   values     UTF-8 value bytes, concatenated

pub(super) const MAGIC: &[u8; 4] = b"SVT\x01";
const COUNTS: usize = 4;
pub(super) const RESERVED: usize = COUNTS + 14 * 4;

/// Borrowed state for restoration. Construction checks only the header, so it
/// is O(1); lookups are bounds-checked and treat corrupt entries as unknown.
pub struct VaultView<'a> {
    bases: [u32; 15],
    value_bounds: [usize; 15],
    ends: &'a [u8],
    values: &'a [u8],
}

impl<'a> VaultView<'a> {
    /// Empty bytes denote an empty vault. Any other error names no values.
    pub fn new(bytes: &'a [u8]) -> Result<Self, String> {
        let invalid = || "Vault state is invalid".to_string();
        if bytes.is_empty() {
            return Ok(Self {
                bases: [0; 15],
                value_bounds: [0; 15],
                ends: &[],
                values: &[],
            });
        }
        if bytes.get(..4) != Some(MAGIC) {
            return Err(invalid());
        }
        let mut bases = [0u32; 15];
        for kind in 0..14 {
            let count = read_u32(bytes, COUNTS + kind * 4).ok_or_else(invalid)?;
            bases[kind + 1] = bases[kind].checked_add(count).ok_or_else(invalid)?;
        }
        let reserved = read_u32(bytes, RESERVED).ok_or_else(invalid)? as usize;
        let kind_ends = (RESERVED + 4)
            .checked_add(reserved.checked_mul(5).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        let ends_start = kind_ends.checked_add(14 * 4).ok_or_else(invalid)?;
        let values_start = ends_start
            .checked_add((bases[14] as usize).checked_mul(4).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        let Some(values) = bytes.get(values_start..) else {
            return Err(invalid());
        };
        let ends = &bytes[ends_start..values_start];
        let mut value_bounds = [0; 15];
        for kind in 0..14 {
            let end = read_u32(bytes, kind_ends + kind * 4).ok_or_else(invalid)? as usize;
            if end < value_bounds[kind] || end > values.len() {
                return Err(invalid());
            }
            // A damaged slot must not shift the next category's value range.
            if bases[kind] == bases[kind + 1] {
                if end != value_bounds[kind] {
                    return Err(invalid());
                }
            } else if read_u32(ends, (bases[kind + 1] as usize - 1) * 4) != Some(end as u32) {
                return Err(invalid());
            }
            value_bounds[kind + 1] = end;
        }
        if value_bounds[14] != values.len() {
            return Err(invalid());
        }
        Ok(Self {
            bases,
            value_bounds,
            ends,
            values,
        })
    }
}

impl VaultView<'_> {
    pub(super) fn slot_end(&self, kind: u8, ordinal: u32) -> Option<usize> {
        let slot = (self.bases[kind as usize] + ordinal - 1) as usize;
        read_u32(self.ends, slot.checked_mul(4)?).map(|end| end as usize)
    }

    pub(super) fn values_len(&self) -> usize {
        self.values.len()
    }

    pub(super) fn value(&self, kind: u8, ordinal: u32) -> Option<&str> {
        let kind = kind as usize;
        let count = self.bases[kind + 1] - self.bases[kind];
        if ordinal == 0 || ordinal > count {
            return None;
        }
        let slot = (self.bases[kind] + ordinal - 1) as usize;
        let end = read_u32(self.ends, slot.checked_mul(4)?)? as usize;
        let start = if ordinal == 1 {
            self.value_bounds[kind]
        } else {
            read_u32(self.ends, (slot - 1).checked_mul(4)?)? as usize
        };
        if start >= end || start < self.value_bounds[kind] || end > self.value_bounds[kind + 1] {
            return None;
        }
        std::str::from_utf8(self.values.get(start..end)?).ok()
    }
}

pub(super) fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}
