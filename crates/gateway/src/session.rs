use std::{borrow::Cow, collections::HashMap, ops::Range};

use strapd_core::sanitize::{Selection, Vault, tokenize};

use crate::{
    json::{self, Error},
    protocol::{self, Format, Leaf, Provider},
};

type CacheKey = ([u8; 16], Format);
type Cache = HashMap<CacheKey, Option<String>>;
type Edits = Vec<(Range<usize>, String)>;
const MAX_CACHE_ENTRIES: usize = 4096;

pub struct Session {
    vault: Vault,
    key: [u8; 32],
    cache: Cache,
}

pub struct Redacted<'a> {
    pub body: Cow<'a, str>,
    pub vault: Vec<u8>,
}

impl Session {
    pub fn new(vault: Vault, key: [u8; 32]) -> Self {
        Self {
            vault,
            key,
            cache: HashMap::new(),
        }
    }

    pub fn redact<'a, E>(
        &mut self,
        provider: Provider,
        input: &'a str,
        commit: impl FnOnce(&Vault, &Vault) -> Result<(), E>,
    ) -> Result<Redacted<'a>, E>
    where
        E: From<Error>,
    {
        let leaves = provider.request_leaves(input)?;
        let mut vault = self.vault.clone();
        for leaf in &leaves {
            let decoded = json::decoded(&input[leaf.range.clone()])?;
            let mut reserve = |text: &str| -> Result<Option<String>, Error> {
                vault
                    .reserve_literal_tokens(text)
                    .map_err(|_| "vault reservation failed")?;
                Ok(None)
            };
            match leaf.format {
                Format::Text => {
                    reserve(&decoded)?;
                }
                Format::Arguments => {
                    protocol::edit_arguments(&decoded, reserve)?;
                }
            }
        }
        let mut use_cache = true;
        let (edits, cache) = loop {
            let starting_state = vault.revision();
            let (edits, cache) = self.pass(&leaves, input, &mut vault, use_cache)?;
            if starting_state == vault.revision() {
                break (edits, cache);
            }
            // Newly learned values must also protect previously cached strings.
            use_cache = false;
        };
        let changed = self.vault.revision() != vault.revision();
        let snapshot = vault.to_bytes().map_err(|_| "vault snapshot failed")?;
        if changed {
            commit(&self.vault, &vault)?;
            self.vault = vault;
        }
        if !use_cache || self.cache.len() + cache.len() > MAX_CACHE_ENTRIES {
            self.cache.clear();
        }
        self.cache.extend(cache.into_iter().take(MAX_CACHE_ENTRIES));
        Ok(Redacted {
            body: json::splice(input, edits),
            vault: snapshot,
        })
    }

    fn pass(
        &self,
        leaves: &[Leaf],
        input: &str,
        vault: &mut Vault,
        use_cache: bool,
    ) -> Result<(Edits, Cache), Error> {
        let mut edits = Vec::new();
        let mut additions = HashMap::new();
        for leaf in leaves {
            let raw = &input[leaf.range.clone()];
            let digest = blake3::keyed_hash(&self.key, raw.as_bytes());
            let key = (
                digest.as_bytes()[..16].try_into().expect("128-bit digest"),
                leaf.format,
            );
            let cached = use_cache.then(|| self.cache.get(&key)).flatten();
            let replacement = match cached.or_else(|| additions.get(&key)) {
                Some(previous) => previous.clone(),
                None => {
                    let replacement = rewrite_leaf(raw, leaf.format, vault)?;
                    if replacement
                        .as_ref()
                        .is_none_or(|text| text.len() <= 16 * 1024)
                    {
                        additions.insert(key, replacement.clone());
                    }
                    replacement
                }
            };
            if let Some(replacement) = replacement {
                edits.push((leaf.range.clone(), replacement));
            }
        }
        Ok((edits, additions))
    }
}

fn rewrite_leaf(raw: &str, format: Format, vault: &mut Vault) -> Result<Option<String>, Error> {
    let value = json::decoded(raw)?;
    let mut tokenize_value = |text: &str| {
        tokenize(text, Selection::ALL, vault)
            .map(|result| match result {
                Cow::Owned(text) => Some(text),
                Cow::Borrowed(_) => None,
            })
            .map_err(|_| "vault tokenization failed")
    };
    let redacted = match format {
        Format::Text => tokenize_value(&value)?.map_or(Cow::Borrowed(value.as_ref()), Cow::Owned),
        Format::Arguments => protocol::edit_arguments(&value, tokenize_value)?,
    };
    Ok((redacted != value).then(|| serde_json::to_string(&redacted).expect("string serializes")))
}
