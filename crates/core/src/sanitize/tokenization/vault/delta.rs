use super::{Vault, read_u32};
use crate::sanitize::tokenization::token::Token;

impl Vault {
    /// Encode additions made since a clone of this vault was taken.
    pub fn encode_delta(&self, previous: &Self) -> Result<Vec<u8>, String> {
        let mut reservations = Vec::new();
        let mut entries = Vec::new();
        for (kind, (current, old)) in self.kinds.iter().zip(&previous.kinds).enumerate() {
            let added = current
                .values
                .get(old.values.len()..)
                .ok_or("Invalid vault history")?;
            for &ordinal in current.reserved.difference(&old.reserved) {
                reservations.push((kind as u8, ordinal));
            }
            for (index, value) in added.iter().enumerate() {
                if let Some(value) = value {
                    entries.push(kind as u8);
                    entries.extend_from_slice(&super::as_u32(value.len())?.to_le_bytes());
                    entries.extend_from_slice(value.as_bytes());
                } else {
                    let ordinal = super::as_u32(old.values.len() + index + 1)?;
                    if !old.reserved.contains(&ordinal) {
                        reservations.push((kind as u8, ordinal));
                    }
                }
            }
        }
        let mut bytes = super::as_u32(reservations.len())?.to_le_bytes().to_vec();
        for (kind, ordinal) in reservations {
            bytes.push(kind);
            bytes.extend_from_slice(&ordinal.to_le_bytes());
        }
        bytes.extend(entries);
        Ok(bytes)
    }

    /// Apply an append record and preserve the original state on an invalid record.
    pub fn apply_delta(&mut self, bytes: &[u8]) -> Result<(), String> {
        let checkpoint = self.checkpoint();
        let mut reservations = Vec::new();
        let result = self.apply_record(bytes, &mut reservations);
        if result.is_err() {
            self.rollback(checkpoint, &reservations);
        }
        result
    }

    fn apply_record(&mut self, bytes: &[u8], reservations: &mut Vec<Token>) -> Result<(), String> {
        const INVALID: &str = "Invalid vault record";
        let count = read_u32(bytes, 0).ok_or(INVALID)? as usize;
        let start = count
            .checked_mul(5)
            .and_then(|size| size.checked_add(4))
            .ok_or(INVALID)?;
        let (encoded_reservations, _) = bytes.get(4..start).ok_or(INVALID)?.as_chunks::<5>();
        for reservation in encoded_reservations {
            let kind = reservation[0];
            let ordinal = read_u32(reservation, 1).ok_or(INVALID)?;
            if kind as usize >= self.kinds.len() || ordinal == 0 {
                return Err(INVALID.into());
            }
            let token = Token {
                kind,
                ordinal,
                len: 0,
            };
            if !self.reserve(token)? {
                return Err(INVALID.into());
            }
            reservations.push(token);
        }
        let mut record = bytes.get(start..).ok_or(INVALID)?;
        while !record.is_empty() {
            let kind = record[0];
            let length = read_u32(record, 1).ok_or(INVALID)? as usize;
            let end = 5usize.checked_add(length).ok_or(INVALID)?;
            let value =
                std::str::from_utf8(record.get(5..end).ok_or(INVALID)?).map_err(|_| INVALID)?;
            if kind as usize >= self.kinds.len() || value.is_empty() || self.contains(kind, value) {
                return Err(INVALID.into());
            }
            self.ordinal(kind, value)?;
            record = &record[end..];
        }
        Ok(())
    }
}
