## Why

Secret and PII sanitization is one-way. Clients that send text to a model or service need the original values back in the response, byte-exact and as the response streams. Without that, they must either leak values or lose them (GitHub issue #49). The main consumer is a gateway that embeds the portable WASM package in a latency-sensitive request path. Restoration therefore has to cost microseconds per streamed chunk, whatever the vault size.

## What Changes

- **Core:** add reversible tokenization. Selected secrets and PII are replaced in one pass with numbered, category-named tokens (`[PASSWORD_1]`, `[EMAIL_2]`) backed by a caller-held vault.
- **Vault:**
  - A value keeps its token across calls, and literal token text in the input is never reused.
  - The vault serializes to an opaque, versioned binary state that can be read in place, so restoration never parses it.
- **Restoration:**
  - Whole-text restoration, plus a streaming restorer that holds back at most one partial token.
  - A stateless chunk step for hosts that keep the carry themselves.
  - Per-category restore selection, and an optional JSON-string escape for values restored inside JSON.
- **Detectors:** existing detectors treat these tokens as already-redacted values, so re-sanitizing tokenized text leaves tokens intact.
- **CLI:** add `strapd sanitize tokenize` and `strapd sanitize detokenize`:
  - A vault file that is private to the user.
  - Byte-exact output with no appended newline.
  - Detokenization streams stdin and flushes as input arrives.
- **Portable WASM:** add stateless `tokenize` (batched texts) and `detokenize` (carry + chunk) exports, as an additive WIT minor version.
- **Docs:** usage, security and integration notes.
- **Cleanup:** remove all research prototypes and temporary measurement files as part of the change.

## Capabilities

### New Capabilities
- `reversible-redaction`: Tokenizing secrets and PII with a vault and restoring them, whole or streamed, across the core library, CLI and portable WASM.

### Modified Capabilities
- `secret-sanitization`: Reversible tokens are treated as already-redacted values, like existing placeholders.

## Impact

- **`crates/core`:**
  - Behaviour-preserving refactor of `sanitize` match collection, span rendering and value grammar.
  - New `sanitize::tokenization` module.
  - New property tests and a criterion bench.
  - No new runtime dependencies.
- **`crates/cli`:** new subcommands, a dedicated stdout-writing dispatch path, vault file I/O and a streaming stdin loop.
- **`crates/wasm-portable`:** new WIT types and exports (`strapd:tools@0.3.0`) and contract tests.
- **Docs:** `docs/usage.md`, `README.md`, `AGENTS.md` feature notes, `CHANGELOG.md`.
- **Unchanged:**
  - The browser WASM, WebApp, Pipes and extension. They get follow-up changes on the same core API.
  - Existing mask and pseudonym outputs, apart from token-shaped input text.
