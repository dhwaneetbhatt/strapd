## 1. Detector refactor (`crates/core/src/sanitize`), no behaviour change

- [x] 1.1 Replace secret replacements with `Hit { category, quoted }`, add `add_quoted` and use it in `keys.rs`, render masks with the `Hit::mask()` tie-break, and split `secrets()` into `scan()` plus `pub(crate) fn hits()` (design D12.1)
- [x] 1.2 Add `pii::hits()` and make `Category::name` `pub(crate)` (D12.2)
- [x] 1.3 Make `spans` items `pub(crate)` and pass `&Span<T>` to the `render` closure; update both callers (D12.3)
- [x] 1.4 Run `make rust-test TEST_ARGS="-p strapd-core"`: every existing secret and PII test passes unchanged

## 2. Token grammar

- [x] 2.1 Add `tokenization/token.rs` with `NAMES`, `MAX_LEN`, `Token`, `Scan`, first-letter-dispatch `scan`, `is_token`, `write`, `secret_kind`, `pii_kind` (D1, D13)
- [x] 2.2 Make `syntax::placeholder` and `syntax::value` token-aware (D12.4), and make the PII `marker()` accept complete tokens (D12.5)
- [x] 2.3 Add the secret-sanitization delta scenarios as tests (`password=[PASSWORD_1]` unchanged), and re-run the existing suites

## 3. Vault and state

- [x] 3.1 Add `tokenization/vault.rs`: `Vault` with `ordinal` (skips reserved ordinals), `reserve`, `to_bytes`, and `from_bytes` with full validation (D4, D11, D14)
- [x] 3.2 Add `tokenization/state.rs`: `VaultView::new` (O(1) header) and the bounds-checked lookup; empty bytes mean an empty vault (D11)
- [x] 3.3 Add golden state byte vectors and property tests P8 and P9

## 4. Tokenize

- [x] 4.1 Add `tokenization/mod.rs`: `Selection`, the reservation pre-pass, and unified `tokenize` (D3, D4, D14); re-export from `sanitize`
- [x] 4.2 Create `crates/core/tests/sanitize_tokenization.rs` with the generator and properties P1, P2, P6, P7, plus P11 and P12 marked `#[ignore]` with a reason that links the detector issue (D18)

## 5. Restore

- [x] 5.1 Add `tokenization/restore.rs`: `Escape`, whole `detokenize`, `Restorer` (`push`/`finish`), `detokenize_chunk`, and the JSON escape (D15)
- [x] 5.2 Add properties P3, P4, P5, P10; run the suite once with `PROPTEST_CASES=100000` and record the result for verification
- [x] 5.3 Run `make rust-lint`, `make rust-fmt-check` and `make wasm-build`

## 6. Benchmarks

- [x] 6.1 Add `crates/core/benches/tokenization.rs` with the D19 fixtures, and register it in `Cargo.toml`
- [x] 6.2 Run the bench and check the native gates in the spec requirement "Tokenization and restoration add negligible measured latency"; optimise or report any gap, without relaxing the gates

## 7. CLI (`crates/cli`)

- [x] 7.1 Add `TokenCategoryArgs`, `TokenizeArgs`, `DetokenizeArgs` and `EscapeArg` to `args/sanitize.rs` (D16)
- [x] 7.2 Add vault file I/O: Unix permission check, atomic 0600 save, missing-file error (D16)
- [x] 7.3 Add the tokenize handler and the detokenize handler (whole argument plus a streaming stdin loop with incremental UTF-8 decoding and a flush per read); dispatch both from `main.rs` without the trailing newline (D9, D16)
- [x] 7.4 Add CLI integration tests: pipeline round trip through files, a split token delivered by a delayed pipe, unsafe permissions, missing vault, invalid UTF-8, `--all` combined with a flag, `--escape json`
- [x] 7.5 Verify the CLI flows manually: help text, a round trip of a sample properties file, and streaming through a slow producer

## 8. Portable WASM (`crates/wasm-portable`)

- [x] 8.1 Bump the WIT to `strapd:tools@0.3.0` and add `value-escape`, `tokenized`, `restored`, `tokenize` and `detokenize` (D17); implement the adapter
- [x] 8.2 Add contract tests for both artifacts: round trip, a stream split inside a token, invalid state then recovery, empty state, the export list, and WASI-only core imports
- [x] 8.3 Run `make portable-wasm-build portable-wasm-test`
- [x] 8.4 Measure the portable gates with a disposable Go wazero harness in the session scratchpad, outside the repo; record the results

## 9. Documentation

- [x] 9.1 Update `docs/usage.md`: tokenize/detokenize examples, vault file handling, byte-exact output, streaming, security notes (threat model, restore placement, per-tenant scope, plaintext state), and gateway integration notes (batch tokenize decoded fields, one carry per content block, escape modes, fast path, derived state)
- [x] 9.2 Update the `README.md` overview line, the `AGENTS.md` feature notes if they list features, and `CHANGELOG.md`
- [x] 9.3 Write `verification.md` in this change with the property case counts, the bench and portable measurements (environment, fixtures, medians and percentiles), and the CLI verification results

## 10. Cleanup and review

- [x] 10.1 Delete the research prototype and temporary files: the whole `experiments/reversible-redaction/` tree (vendored sanitizer copy, tests, examples, ABI exports, Go harness with `go.mod`/`go.sum`, `Cargo.lock`, `target/`, `DESIGN.md`), `experiments/bench-*.txt` and `experiments/properties-100k.txt`. Return `experiments/` to its prior empty, untracked state
- [x] 10.2 Delete any other disposable harnesses or fixtures created during implementation (scratchpad, `target/` leftovers). Keep only the criterion bench and the committed regression file of the production suite
- [x] 10.3 Confirm `git status --short` lists only intended production, test, bench, docs and OpenSpec files, with nothing under `experiments/`
- [x] 10.4 Get an independent correctness review of the core tokenization and restoration changes, resolve the findings, then re-run `make rust-fmt-check`, `make rust-lint`, `make rust-test`, `make wasm-build`, `make portable-wasm-test` and `make webapp-lint`
