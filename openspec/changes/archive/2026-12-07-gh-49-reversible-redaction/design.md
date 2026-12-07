## Context

See proposal.md (Why) and specs for requirements.

**Current state:**
- `sanitize::secrets` and `sanitize::pii::sanitize` each collect matches as `spans::Span`, resolve overlaps with `spans::resolve`, and render placeholders.
- Secret matches carry `&'static str` replacement text.
- A JWK member that is not a quoted string is masked as `"\"[REDACTED_CRYPTO_KEY]\""`, with added quotes.
- `syntax::value` treats `]` as a value terminator, except after a leading `[REDACTED_`.
- The PII scanner already skips `[REDACTED_*]` and `[NAME_N]` pseudonym markers.

**Constraints:**
- The primary consumer is a Go gateway. It runs the portable core module in wazero, with pooled instances and many concurrent streams. Calls on an instance are serialized, and an instance cannot be pinned to a stream.
- The portable core module imports only WASI.
- Research and a prototype were completed before this change. They contain a vendored sanitizer copy with these edits, 11 property tests run at 100k cases each, native and wazero benchmarks, and a draft of this design. They live in the untracked `experiments/` directory and may be read during implementation. Task group 10 removes them.

**Measured facts that drove the decisions:**
- Reference environment: Apple M4, rustc 1.97.1 with thin LTO, Go 1.26.2, wazero 1.12.0.
- Parsing a JSON vault inside WASM costs 700 µs at 1k entries and 8.7 ms at 10k. Reading a binary vault in place costs 1.3 µs at 1k and 6.3 µs at 10k (the copy only).
- Restore reaches 1.8–2.2 GB/s natively.
- Tokenize costs 1.0–1.1× the existing two-pass mask.
- The wazero call floor is about 0.7 µs.

## Goals / Non-Goals

**Goals:**
- Byte-exact round trip, with all correctness requirements proven by property tests rather than examples.
- Constant-time restoration per token regardless of vault size, with WASM state held by the host.
- No behaviour change to existing masking or pseudonymization outputs, except for token-shaped input.

**Non-Goals:**
- Browser wasm-bindgen exports, WebApp, Pipes and extension. Follow-ups will use the same core API.
- Field-bound restoration, meaning restoring only after the original key. A model can copy the key, so it is not a security boundary, and it would put a look-back parser on the hot path.
- Restoration statistics.
- Streaming tokenization. Detectors need text that comes later: labels before values, quotes to the close, PEM blocks to end of input.
- Fixing the detector context-stability bugs. See Risks.
- Zeroizing memory. Inputs, outputs and host copies stay unzeroized anyway, so zeroizing only the vault would give a false assurance.

## Decisions

### D1. Token grammar and kinds

The token is `[NAME_N]`. N runs from 1 to `u32::MAX`, in decimal, without leading zeros. The longest token is 25 bytes (`[PHONE_NUMBER_4294967295]`).

The fourteen kinds and their ids are frozen by the state format:

| Id | Name | Id | Name |
|---|---|---|---|
| 0 | `API_KEY` | 7 | `SIGNED_URL` |
| 1 | `AUTH` | 8 | `IP_ADDRESS` |
| 2 | `COOKIE` | 9 | `EMAIL` |
| 3 | `DATABASE` | 10 | `PHONE_NUMBER` |
| 4 | `CRYPTO_KEY` | 11 | `PAYMENT_CARD` |
| 5 | `PASSWORD` | 12 | `AADHAAR` |
| 6 | `TOKEN` | 13 | `PAN` |

- A secret's kind is the bit index of its `sanitize::Category`.
- A PII kind is 8 plus the bit index of its `pii::Category`.

**Why this format:**
- The token describes itself, so restoring is a parse plus an array index, with no hashing and no automaton to build.
- It is ASCII and contains no characters that need JSON escaping, so it passes through any level of JSON nesting unchanged.

**Alternatives rejected:**
- Random suffixes add model tokens and copy errors, and add no protection within one conversation.
- Keyed hashes need hash lookup and let a provider link values across sessions.
- Realistic fake values are unreliable to restore and can collide with real text.

### D2. Identity is the exact bytes of the replaced range

Canonical merging (email domain case, Aadhaar grouping) cannot be reversed. Pseudonym mode keeps its canonical behaviour unchanged.

### D3. One unified detection pass

Unresolved secret and PII spans are resolved once. A merged span takes a secret category if any contributor is a secret; exact-span ties within a group go to the lower kind. Masking retains its existing ordering. There is one render and one copy.

**Alternative rejected:** masking secrets, then masking PII, then mapping placeholders. That needs two copies and loses the span-to-value mapping.

### D4. Literal tokens are reserved by a pre-pass

Before issuing tokens, one `memchr('[')` pass finds complete tokens in the input:
- An ordinal above the issued count goes into a per-kind `BTreeSet`.
- An issued ordinal is a reference and is left alone.

Issuing skips reserved ordinals, recording the skipped slots as holes. Because reservations are stored as a set, a literal like `[EMAIL_4000000000]` costs one set entry, not 4 billion slots.

### D5. JWK members are tokenized without added quotes

This keeps round trips exact and keeps quote-tracking state out of the streaming restorer. It only affects malformed or non-string private members.

### D6. Opaque binary state, readable in place, is the only serialization

There is no JSON vault. The CLI file and WIT both use the state bytes. The layout is in D11.

**Alternative rejected:** a JSON vault, for the cost measured in Context.

### D7. Stateless WASM; the host owns the state bytes and the carry

**Alternatives rejected:**
- WIT resources. In a core module they need host intrinsics, which breaks the WASI-only imports contract, and they pin an instance per stream.
- Host-imported lookup. Every existing host would need to supply a new import.
- Host-side substitution, where WASM returns parts and the host fills in values. That moves the selection, escape and fallback rules into the host.

### D8. Escape modes are `None` and `Json`

Gateways decode SSE events:
- Text deltas need `None`.
- Tool-call `partial_json` fragments need `Json`, written as the inside of one JSON string.

Values are stored in the encoding of their source and escaped only for transport. N-level escaping was rejected because hosts that decode events never need it.

### D9. CLI output is byte-exact with no trailing newline

Other text commands append `\n`. Without this exception, `tokenize | detokenize` would not reproduce its input. Both commands are dispatched in `main.rs` the way `string diff` is, writing stdout directly.

### D10. Core API

The module is `crates/core/src/sanitize/tokenization/`.

| File | Contents |
|---|---|
| `mod.rs` | `Selection`, `tokenize`, the reservation pre-pass, re-exports |
| `token.rs` | `pub(crate)`: `NAMES`, `MAX_LEN = 25`, `Token { kind: u8, ordinal: u32, len: usize }`, `Scan { Complete(Token), Incomplete, Invalid }`, `scan`, `is_token`, `write`, `secret_kind`, `pii_kind` |
| `vault.rs` | `Vault` (owned): issue, reserve, `to_bytes`, `from_bytes` |
| `state.rs` | `VaultView` (borrowed, O(1)), layout constants, `read_u32` |
| `restore.rs` | `Escape`, `detokenize`, `detokenize_chunk`, `Restorer` |

Public API:

```rust
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Selection { pub secrets: Categories, pub pii: pii::Categories }
impl Selection { pub const ALL: Self; }

pub fn tokenize<'a>(input: &'a str, selection: Selection, vault: &mut Vault) -> Cow<'a, str>;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Vault { /* [Kind; 14]; Kind { values: Vec<Option<Box<str>>>, ordinals: HashMap<Box<str>, u32>, reserved: BTreeSet<u32> } */ }
impl Vault {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String>; // empty => default
    pub fn to_bytes(&self) -> Vec<u8>;
}

pub struct VaultView<'a> { /* bases: [u32; 15], ends: &'a [u8], values: &'a [u8] */ }
impl<'a> VaultView<'a> { pub fn new(bytes: &'a [u8]) -> Result<Self, String>; } // empty => empty view

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Escape { None, Json }

pub fn detokenize<'a>(input: &'a str, vault: &VaultView<'_>, selection: Selection, escape: Escape) -> Cow<'a, str>;
pub fn detokenize_chunk(carry: &str, chunk: &str, vault: &VaultView<'_>, selection: Selection, escape: Escape) -> (String, String);

pub struct Restorer { /* carry: [u8; 25], len: usize, selection, escape */ }
impl Restorer {
    pub fn new(selection: Selection, escape: Escape) -> Self;
    pub fn push(&mut self, vault: &VaultView<'_>, chunk: &str, output: &mut String);
    pub fn finish(&mut self, output: &mut String);
}
```

- Restoration takes only `VaultView`. There is no `Lookup` trait, no public `Vault::get` and no public carry accessor.
- Every state error is the string `Vault state is invalid`.

### D11. State layout, version 1

The layout is little-endian with no padding:

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | magic `SVT\x01` |
| 4 | 14 × u32 | `counts[k]`: issued slots for kind k, holes included |
| 60 | u32 | `r`: number of reserved tokens beyond `counts` |
| 64 | r × 5 | reserved entries: `kind: u8`, `ordinal: u32` |
| 64 + 5r | 14 × u32 | `kind_ends`: cumulative value end for each kind |
| 120 + 5r | Σcounts × u32 | `ends`: cumulative end offsets into values, kind 0..13 then ordinal order. A hole repeats the previous end. |
| … | rest | `values`: concatenated UTF-8 |

**`VaultView::new`** does an O(1) check:
- the magic is present
- the prefix sums of counts use checked arithmetic
- the region bounds use checked arithmetic, and the values start lies within the input
- kind boundaries are ordered and agree with the last slot of each nonempty kind and the total value length

**`VaultView` lookup:**
- `ordinal == 0` or `ordinal > count` returns `None`.
- `start` is the previous slot's end, or the kind's start for its first slot. Empty or out-of-kind ranges return `None`.
- The value slice is bounds-checked, then decoded with `from_utf8`. Any failure returns `None`, so the token stays as written.

**`Vault::from_bytes`** does a full O(n) validation:
- the header is valid
- every reserved entry has `kind < 14`, `ordinal > counts[kind]`, and no duplicates
- `ends` never decreases, and the last end equals the values length
- every value is non-empty, valid UTF-8 and unique within its kind

**`to_bytes`** panics with `vault exceeds 4 GiB` only if total value bytes exceed `u32::MAX`. That cannot happen in wasm32.

A layout change requires a new magic version byte. Golden byte vectors pin the format.

### D12. Detector integration (behaviour-preserving)

1. **`sanitize/mod.rs`:**
   - Replace secret replacements with `Hit { category, quoted }`. `add` pushes `quoted: false`. A new `add_quoted` replaces the one quoted-placeholder call in `keys.rs`.
   - `Hit::mask()` returns the quoted or plain placeholder. Mask render resolves ties by `a.mask().cmp(b.mask())`, which keeps today's ordering.
   - Split `secrets()` into `scan() -> Matches`. Add `pub(crate) fn hits(input, categories) -> Vec<Span<Hit>>`, which returns spans unresolved.
2. **`sanitize/pii/mod.rs`:** add `pub(crate) fn hits(input, categories) -> Vec<Span<Category>>`, using `scanner::scan(.., false)`. Make `Category::name` `pub(crate)`.
3. **`sanitize/spans.rs`:** make the items `pub(crate)`. The `render` closure becomes `FnMut(&'s Span<T>, &mut String)`. Update the two existing callers.
4. **`sanitize/syntax.rs`:**
   - `placeholder` returns `token::is_token(trimmed) ||` the existing list.
   - In `value()`, before the `[REDACTED_` branch: if `token::scan(&bytes[start..])` is `Complete(t)`, set `end = start + t.len`.

   Without the `value()` change, `password=[PASSWORD_1]` is re-read as the value `[PASSWORD_1`. The idempotence property found this.
5. **`sanitize/pii/scanner.rs` `marker()`:** additionally accept any complete token. This is a superset of today's markers.

All 54 existing secret and PII tests pass on the prototype with these edits.

### D13. `token::scan`

- If `bytes[0]` is not `[`, the result is `Invalid`.
- If `bytes` is just `[`, the result is `Incomplete`.
- Dispatch on the first letter limits the candidates:

  | First letter | Kinds |
  |---|---|
  | `A` | 0, 1, 12 |
  | `C` | 2, 4 |
  | `D` | 3 |
  | `P` | 5, 10, 11, 13 |
  | `T` | 6 |
  | `S` | 7 |
  | `I` | 8 |
  | `E` | 9 |
  | anything else | `Invalid` |

  This dispatch made bracket-heavy restore 5× faster (433 → 2,222 MiB/s).
- For each candidate:
  - Compare the shared name prefix. Input that ends inside the name is `Incomplete` for that candidate.
  - Then parse `_`, 1 to 10 digits (no leading `0`, value ≤ `u32::MAX`), then `]`. Input that ends part-way is `Incomplete`.
- The result is the first `Complete`. Otherwise it is `Incomplete` if any candidate is still possible, else `Invalid`.
- `scan` never reads more than 25 bytes.

### D14. `tokenize`

1. Run the reservation pre-pass (D4).
2. Collect `secrets::hits` mapped to kinds, plus `pii::hits` mapped to kinds.
3. Resolve spans using the category precedence in D3.
4. Render `token::write(kind, vault.ordinal(kind, &input[range]))`.

`Vault::ordinal` works as follows:
- A known value returns its existing ordinal.
- Otherwise, starting at `values.len() + 1`, each reserved ordinal is removed from the set and pushed as `None`.
- The value is then pushed as `Some(value)`, indexed, and its ordinal returned.

Input with no matches returns borrowed text.

### D15. Restoration

**Whole text (`detokenize`):**
- Use `memchr('[')` to find candidates, and `scan` each one.
- A `Complete` token that is restorable (selected and present): copy the text before it, write the escaped value, and skip the token.
- A `Complete` token that is not restorable: skip it and leave it as written.
- Anything else: advance one byte.
- With no replacements, return the input borrowed.

**Streaming (`Restorer::push`):**
1. **While a carry exists and input remains,** take one byte:
   - Non-ASCII: release the carry as text and stop this loop.
   - Otherwise append the byte and `scan` the carry:
     - `Incomplete`: continue.
     - `Complete`: emit the value or the carried text, and clear the carry.
     - `Invalid`: reflow. Emit the carry up to the next `[` inside it (only the just-appended byte can be one) and keep the rest.
2. **Over the rest of the chunk,** use the whole-text loop, except:
   - `Incomplete` (only possible at the chunk end) copies the tail into the carry.
   - `Invalid` advances one byte.
3. **`finish`** releases the carry as text.

The carry is always ASCII and under 25 bytes.

**`detokenize_chunk`** creates a fresh restorer, calls `push(carry)` then `push(chunk)`, and returns `(output, carry)`. Host-supplied carry text needs no validation; anything unexpected is simply processed as text.

**JSON escape (`Escape::Json`):**

| Character | Written as |
|---|---|
| `"` | `\"` |
| `\` | `\\` |
| U+0008 | `\b` |
| U+000C | `\f` |
| `\n` | `\n` |
| `\r` | `\r` |
| `\t` | `\t` |
| other U+0000–U+001F | `\u00xx` (lowercase hex) |
| everything else | unchanged |

If the value has none of these characters, it is pushed without per-character work.

### D16. CLI

- **Arguments:**
  - A new `TokenCategoryArgs` holds `--all` plus the 14 flags, with neutral help text such as "API keys". `SecretsArgs` and `PiiArgs` are untouched.
  - `SanitizeOperation::Tokenize(TokenizeArgs { text, vault: PathBuf, categories })` and `Detokenize(DetokenizeArgs { text, vault, categories, escape: EscapeArg })`. `EscapeArg` uses `ValueEnum` with `none` (the default) and `json`.
- **Vault file:**
  - On Unix, refuse when `metadata.mode() & 0o077 != 0`, with `Vault file is accessible by other users; run chmod 600 <PATH>`.
  - Saving:
    1. Write to `<dir>/.<name>.<pid>.tmp` with `create_new` and mode `0o600`.
    2. `sync_all`, then `rename` over the target.
    3. Save before writing output, so tokens are never printed without stored values.
  - Detokenize without a file fails with `Vault file not found: <PATH>`.
  - Concurrent writers are last-writer-wins, as documented.
- **Detokenize on stdin:**
  - Read the first chunk before opening the vault so upstream tokenization can save it first.
  - Read into a 64 KiB buffer.
  - Decode UTF-8 incrementally, keeping an incomplete tail of up to 3 bytes. Invalid input fails with `Input is not valid UTF-8`.
  - `push`, then write and `flush` after every read. At EOF, `finish`, write and flush.
  - A terminal with no argument gets the existing missing-input guidance.

### D17. Portable WIT `strapd:tools@0.3.0`

```wit
enum value-escape { none, json }
record tokenized { texts: list<string>, state: list<u8> }
record restored { text: string, carry: string }
tokenize: func(texts: list<string>, state: list<u8>, secrets: u8, pii: u8) -> result<tokenized, string>;
detokenize: func(carry: string, chunk: string, state: list<u8>, secrets: u8, pii: u8, escape: value-escape) -> result<restored, string>;
```

- **`tokenize`** loads the state with `from_bytes` once, tokenizes each text, and calls `to_bytes` once. Batching matters because `from_bytes` costs about 1.4 ms at 10k entries in wazero.
- **`detokenize`** calls `VaultView::new` and then `detokenize_chunk`.
- PII bits are masked to 63.

### D18. Tests

Properties live in `crates/core/tests/sanitize_tokenization.rs`:
- The case count defaults to 4096 and can be overridden with `PROPTEST_CASES`.
- The regression file is committed.

The generator concatenates 0–24 fragments drawn from:
- printable ASCII and `\PC` Unicode noise
- separators and quoting characters
- bracket noise: `[`, `]`, `[x]`, `[TODO]`, links, partial tokens, `[EMAIL_0]`, `[EMAIL_01]`, over-long ordinals, `[REDACTED_*]`
- literal tokens
- templated secrets: properties, env, JSON with an escaped quote, YAML, Bearer, `api_key`, `ghp_`, `sk-proj-`, postgres userinfo, S3 signature, PEM, JWK, Cookie
- PII: emails with mixed-case domains, IPv4, an Indian phone number, a test card number, PAN

Properties:

| | Property |
|---|---|
| P1 | Round trip with a fresh vault, for any tokenize selection |
| P2 | Round trip after 1–3 prior turns, for x where restoring x itself changes nothing |
| P3 | `Restorer` streaming and `detokenize_chunk` chaining equal whole restore, for any cut set, selection and escape; the carry stays under 25 bytes |
| P4 | Single-byte streaming over arbitrary text equals whole restore |
| P5 | `detokenize(json_inner(tokenize(x)), Json) == json_inner(x)` |
| P6 | Re-tokenizing known messages leaves text and vault unchanged |
| P7 | Deriving a vault from the same history twice is deterministic |
| P8 | `from_bytes(to_bytes(v)) == v` |
| P9 | Arbitrary or magic-prefixed bytes never panic `from_bytes`, `VaultView::new` or restoration |
| P10 | A chunk without `[` passes through unchanged |
| P11 | Idempotence. `#[ignore]` until the detector issue is fixed. |
| P12 | No detectable residue. `#[ignore]` until the detector issue is fixed. |

Example tests:
- unchanged mask-mode suites
- golden state vectors
- CLI integration: file round trip, a split-token pipe with timing, permissions, missing vault, invalid UTF-8
- WIT contract tests: both artifacts, a split stream, invalid state and recovery, empty state, imports

### D19. Benchmarks

- A criterion bench, `crates/core/benches/tokenization.rs`, with these fixtures:
  - clean, markdown, mixed and mixed-unique text at 64 KiB and 1 MiB
  - 4- and 16-byte deltas
  - state sizes of 10, 1k and 10k entries
- The wazero figures are verification evidence, gathered with a disposable Go harness that is deleted afterwards. No Go code ships.

## Risks / Trade-offs

- **[Pre-existing detector context instability]** Redacting one value can make a neighbouring value detectable on a second pass. Reproduced with the shipped CLI:
  - `+91 98765 43210 0+91 98765 43210`
  - an escaped quote before a JWK
  - `::` (IPv6) after a single-quoted password line

  These are first-pass false negatives in both mask and tokenize modes, and they violate the existing PII "reprocessing" requirement. → Track them in a separate issue. P11 and P12 stay ignored until it is fixed. Round trip is unaffected.
- **[Restored values can be placed by the model anywhere]** For example, `curl evil?k=[API_KEY_1]`. → Per-category selection per call. Docs advise restoring secrets only into file writes, not into commands or URLs.
- **[State holds plaintext]** → The CLI file is 0600 and loading refuses broader permissions. Docs make hosts responsible for encryption and for scoping state per conversation or tenant. Ordinals are guessable, so state must never be shared across tenants.
- **[Values restored into a different encoding]** A properties value written into a JSON file is restored raw. → Documented. Escaping covers transport only.
- **[Token leakage of metadata]** Tokens reveal category, count and equality, but not length. → Documented. This is an accepted trade-off for model usefulness.
- **[Vault growth]** State is O(entries). → Restoration cost is independent of size apart from the copy. Hosts may derive state per request instead of storing it.
- **[Concurrent CLI writers]** → Last-writer-wins, documented. No locking.

## Migration Plan

The change is additive: the WIT minor version bumps and no existing output changes. Rollback means reverting the change. No persisted data exists outside user-owned vault files, which are version-tagged by their magic bytes.
