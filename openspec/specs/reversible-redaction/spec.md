# Reversible Redaction Specification

## Purpose

Let clients redact secrets and PII before text leaves their control and restore the exact original values when text comes back, including streamed text, through the core library, CLI and portable WASM.

## Requirements

### Requirement: Tokens identify category and value
Tokenization SHALL replace each selected secret or PII match with a token of the form `[NAME_N]`.
- NAME SHALL be one of `API_KEY`, `AUTH`, `COOKIE`, `DATABASE`, `CRYPTO_KEY`, `PASSWORD`, `TOKEN`, `SIGNED_URL`, `IP_ADDRESS`, `EMAIL`, `PHONE_NUMBER`, `PAYMENT_CARD`, `AADHAAR` or `PAN`, according to the match's category.
- N SHALL be a decimal ordinal from 1 to 4294967295 without leading zeros, issued per category in order of first surviving occurrence.
- Byte-identical values in the same category SHALL share a token. Values that differ in any byte SHALL receive different tokens.
- Secret and PII detection SHALL use the existing detectors and category selection.
- Where matches overlap, the complete overlapping text SHALL be replaced once, and a secret category SHALL take precedence whenever any match in the merged span is a secret.
- Text outside matches SHALL be preserved byte-for-byte. Text with no selected matches SHALL be returned unchanged.

#### Scenario: Repeated and distinct values
- **WHEN** a text containing the same password twice and a different password once is tokenized into an empty vault
- **THEN** both occurrences of the first password become `[PASSWORD_1]` and the other becomes `[PASSWORD_2]`

#### Scenario: Differently formatted values stay distinct
- **WHEN** the same email address appears with differently cased domains
- **THEN** each spelling receives its own `EMAIL` token so that each can be restored exactly

### Requirement: Restoration reproduces the original text
Restoring tokenized text with the vault that produced it, with every category selected and no escaping, SHALL reproduce the original input byte-for-byte. This SHALL hold for any input, including Unicode, CRLF, quoting, escaped characters, existing redaction placeholders and token-like text.

#### Scenario: Properties file round trip
- **WHEN** a properties file containing database URLs, passwords, API keys and email addresses is tokenized and the result is restored
- **THEN** the restored text equals the original file exactly

#### Scenario: Values written back in a new position
- **WHEN** a response contains a token from the vault in a position different from the original text
- **THEN** restoration replaces it with the original value

### Requirement: Vault persists identity across calls
A vault SHALL carry token assignments across tokenization calls.
- A value already in the vault SHALL keep its token.
- New values SHALL continue the per-category numbering.
- Tokenizing a text whose matches are all already in the vault SHALL produce the same output as before and leave the vault unchanged.
- Tokenizing the same sequence of texts from an empty vault SHALL always produce identical outputs and an identical vault.

#### Scenario: Multi-turn conversation
- **WHEN** a value tokenized in an earlier turn appears again in a later turn
- **THEN** it receives the same token as before

#### Scenario: Re-deriving a vault from history
- **WHEN** the same ordered history is tokenized twice, each time from an empty vault
- **THEN** both runs produce identical tokenized texts and identical vault state

### Requirement: Literal token text is never reassigned
Token-shaped text present in an input before tokenization SHALL NOT be issued to a different value, so that it still restores as written. A literal token whose ordinal the vault has already issued SHALL be treated as a reference to that vault value. Reserving literal ordinals SHALL NOT consume memory proportional to the ordinal's numeric size.

#### Scenario: User text contains a token-shaped string
- **WHEN** an input contains the literal text `[EMAIL_1]` and an email address, and is tokenized into an empty vault
- **THEN** the email receives `[EMAIL_2]` and restoration returns the literal `[EMAIL_1]` unchanged

### Requirement: Restoration is selective and conservative
Restoration SHALL replace only complete tokens whose category is selected and whose ordinal holds a value in the vault. Unknown ordinals, unselected categories, malformed or partial tokens, case-changed tokens and all other text SHALL be emitted exactly as written. Restoration SHALL NOT report counts or other metadata.

#### Scenario: Withhold secrets, restore PII
- **WHEN** a response containing `[PASSWORD_1]` and `[EMAIL_1]` is restored with only PII categories selected
- **THEN** the email is restored and `[PASSWORD_1]` remains as written

#### Scenario: Mangled token
- **WHEN** a response contains `[email_1]`, `[EMAIL_01]` or `[EMAIL_9]` for a vault without that ordinal
- **THEN** each is emitted unchanged

### Requirement: Restored values can be escaped for JSON strings
Restoration SHALL offer a JSON-string escape mode in which each restored value is written as the inside of a JSON string:
- `"`, `\`, backspace, form feed, newline, carriage return and tab are written as their short escapes.
- Other control characters below U+0020 are written as lowercase `\u00xx`.
- All other characters are written unchanged.

Text outside tokens SHALL never be escaped.

#### Scenario: Restore into a JSON fragment
- **WHEN** a value containing a double quote and a newline is restored with JSON-string escaping into a streamed JSON fragment
- **THEN** the fragment decodes to the original value

### Requirement: Streaming restoration matches whole-text restoration
Streaming restoration SHALL produce output identical to whole-text restoration of the concatenated input for every way of dividing that input into chunks, including single characters.
- It SHALL hold back at most one incomplete token prefix, of fewer than 25 bytes, and emit all other text immediately.
- A stateless form SHALL accept a carry and a chunk and return the output and the next carry. The host SHALL append the final carry verbatim at end of stream.
- An empty carry with a chunk containing no `[` SHALL return the chunk unchanged with an empty carry, so hosts may skip the call.

#### Scenario: Token split across chunks
- **WHEN** `[PASS` and `WORD_1] ok` arrive as separate chunks
- **THEN** nothing of the token is emitted after the first chunk and the restored value followed by ` ok` is emitted after the second

#### Scenario: Partial token at end of stream
- **WHEN** a stream ends while `[EMAIL_` is carried
- **THEN** `[EMAIL_` is emitted unchanged

### Requirement: Vault state is opaque, versioned and safe to load
Vault state SHALL be exchanged as opaque versioned bytes.
- Empty bytes SHALL denote an empty vault.
- Restoration SHALL use state without validating or parsing all of it, at a cost independent of the number of vault entries.
- Loading state for tokenization SHALL fully validate it.
- Malformed state SHALL produce the error `Vault state is invalid`, or SHALL leave affected tokens unrestored during restoration. It SHALL never crash, and SHALL never reveal values or token text in errors.
- Serializing and loading a vault SHALL preserve it exactly.

#### Scenario: Corrupt state
- **WHEN** arbitrary or truncated bytes are supplied as vault state
- **THEN** tokenization reports `Vault state is invalid`, restoration either reports the same error or leaves tokens unchanged, and subsequent valid calls succeed

### Requirement: Vault capacity errors are recoverable
If a vault would exceed the supported encoding limits, tokenization or serialization SHALL return `Vault capacity exceeded` without including input values. Failed tokenization SHALL leave the caller's vault unchanged. The CLI SHALL leave its vault file unchanged and emit no tokenized output on such an error.

#### Scenario: Tokenization exceeds the vault capacity
- **WHEN** appending values would exceed the maximum representable vault size
- **THEN** the operation returns a capacity error and the previous assignments remain usable

### Requirement: CLI tokenizes and detokenizes with a private vault file
The CLI SHALL provide `strapd sanitize <pii|secrets|all> [TEXT] --tokenize --vault <PATH>` and `strapd sanitize <pii|secrets|all> [TEXT] --detokenize --vault <PATH> [--escape none|json]`. The mode flags SHALL be mutually exclusive. Without a mode flag, each scope SHALL apply its existing one-way sanitization, or both one-way sanitizers for `all`.

Shared behaviour:
- The `secrets` scope SHALL only check secret categories and SHALL accept `--api-keys`, `--auth`, `--cookies`, `--databases`, `--crypto-keys`, `--passwords`, `--tokens` and `--signed-urls`. The `pii` scope SHALL only check PII categories and SHALL accept `--ip-addresses`, `--emails`, `--phone-numbers`, `--payment-cards`, `--aadhaar` and `--pan`.
- In a scoped command, omitting category flags or passing `--all` SHALL select every category in that scope. Combining `--all` with a category flag SHALL be rejected.
- The `all` scope SHALL run every supported check without category filters, including checks added in the future. Combined masking and tokenization SHALL detect against the original text and merge overlaps before replacing values.
- `--vault` SHALL only be accepted in reversible modes. `--escape` SHALL only be accepted with `--detokenize`. `--pseudonymize` SHALL only be accepted in the one-way `pii` mode.
- Both SHALL write output byte-exact without appending a newline.
- Both SHALL refuse an existing vault file that is readable or writable by other users on Unix, with guidance to restrict its permissions.
- Errors SHALL NOT echo input values or vault contents.

`tokenize`:
- It SHALL read the whole input from the argument or stdin, start from an empty vault when the file does not exist, and otherwise load it.
- It SHALL store the updated vault atomically with owner-only permissions before writing output.

`detokenize`:
- It SHALL require an existing vault file.
- It SHALL restore an argument whole.
- It SHALL restore stdin as a stream, writing and flushing restored output after each read without waiting for end of input.
- It SHALL reject input that is not valid UTF-8.

#### Scenario: Pipeline round trip
- **WHEN** a file is piped through `strapd sanitize all --tokenize --vault v` and then `strapd sanitize all --detokenize --vault v`
- **THEN** the final output equals the file byte-for-byte

#### Scenario: Each scope restores only its own tokens
- **WHEN** input contains tokens for PII and secret values in the same vault
- **THEN** `sanitize pii --detokenize` restores only PII, `sanitize secrets --detokenize` restores only secrets, and `sanitize all --detokenize` restores both

#### Scenario: Streaming stdin
- **WHEN** detokenize reads stdin that delivers a token split across two writes separated by a pause
- **THEN** text before the token is written before the pause and the restored value is written once the token completes

#### Scenario: Unsafe vault permissions
- **WHEN** the vault file is group- or world-accessible on Unix
- **THEN** the command fails without reading the vault and explains how to restrict permissions

### Requirement: Windows CLI vault permissions are private
On Windows the CLI SHALL create vault files granting access only to the current user without inheriting directory grants. Before reading vault bytes it SHALL verify the permissions and owner on the opened file. When the permissions cannot be verified or the file grants access to others, the command SHALL fail with guidance to use an owner-only vault.

#### Scenario: Vault in a directory with inherited grants
- **WHEN** a Windows user tokenizes input into a new vault
- **THEN** the vault grants access only to that user, even if the containing directory grants access to other users

#### Scenario: Shared Windows vault
- **WHEN** another account or a group is granted access to a Windows vault
- **THEN** tokenization and detokenization refuse the vault before reading its contents

### Requirement: Portable WASM exposes stateless tokenization and restoration
The portable package SHALL export the following, keeping all state with the host:

- `tokenize(texts, state, secrets, pii)`:
  - Tokenizes the texts in order with one vault.
  - Returns the tokenized texts and the updated state.
- `detokenize(carry, chunk, state, secrets, pii, escape)`:
  - Returns the restored text and the next carry, following the streaming requirement.
  - `escape` is `none` or `json`.

Common rules:
- `secrets` and `pii` SHALL use the existing secret and PII category bit masks.
- Tokenization SHALL return an error for invalid state. Restoration SHALL return an error for an invalid header or inconsistent category boundaries, and SHALL leave an affected token unchanged if its slot cannot be read safely.
- Results SHALL equal the core library's results, and the module SHALL add no imports beyond those already required.

#### Scenario: Gateway-style stream
- **WHEN** a host tokenizes a request's texts, then restores a streamed response chunk by chunk, passing each returned carry to the next call
- **THEN** the concatenated output equals whole-text restoration of the response

### Requirement: Tokenization and restoration add negligible measured latency
Tokenization SHALL cost no more than 1.15 times the existing secret-plus-PII masking of the same input. Native whole-text restoration SHALL sustain at least 1 GiB/s on mixed and bracket-heavy text, and SHALL not allocate for text without restorable tokens.

On the reference environment:
- Native streaming restoration of 16-byte chunks SHALL have p99 at or below 2 µs.
- Portable restoration of one streamed chunk, measured through a Go wazero host including argument copies, SHALL have a median at or below 1.5 µs for chunks without `[`.
- It SHALL also have a median at or below 3 µs for a token chunk with a 1,000-entry vault, and at or below 15 µs with a 10,000-entry vault.
- Portable tokenization of 64 KiB of mixed text SHALL have a median at or below 2.5 ms.

Measurements SHALL record the environment, the fixtures and the median and p95/p99 values.

#### Scenario: Measure restoration independent of vault size
- **WHEN** a single token chunk is restored with vaults of 10, 1,000 and 10,000 entries
- **THEN** native restoration time does not grow with vault size and portable time grows only with the state copy
