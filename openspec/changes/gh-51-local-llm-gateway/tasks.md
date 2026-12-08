## 1. Proof of concept

**PoC checkpoint.** [Verification](verification.md) records both providers. The user deferred work on the latency targets and approved implementation after the Codex report.

- [x] 1.1 Create the untracked `experiments/gateway-poc/` crate (outside the workspace): a tokio and hyper loopback proxy with a secret prefix that forwards `/v1/messages` to `api.anthropic.com` (D1, D2)
- [x] 1.2 Record Claude Code traffic with a fake-secret fixture project: endpoints, headers, `Content-Encoding`, the session id across `--resume`, and a base URL with a path prefix (P10). Save the transcripts, which contain only fake values, as mock-upstream fixtures
- [x] 1.3 Implement the byte-splicing scanner with the D6 rules and the per-string cache (D4, D5), plus a gateway-side known-value pass (D8 prototype) and an in-memory vault
- [x] 1.4 Implement SSE restoration with a restorer per block, the fast path and carry flush at block end, plus non-streaming restoration (D7)
- [x] 1.5 Run P1–P4 with the available Claude Code login and check the upstream bodies against the fixture values. The Team run passed. Pro/Max compatibility remains unverified.
- [x] 1.6 Measure P5–P9 against the in-process mock upstream and with Criterion. Include matcher build cost on native and portable WASM
- [x] 1.7 Write `verification.md` (PoC section): environment, every P-result with numbers, and what the PoC disproved
- [x] 1.8 Revise design.md, the specs and this task list from the results. Report missed latency targets and record the user’s decision before group 2

- [x] 1.9 Run a synthetic Codex CLI session over Responses HTTP/SSE, verify the read, patch, echo and reasoning round trip, and report latencies and protocol observations before production work

## 2. Core: known-value matching

- [x] 2.1 Add `aho-corasick` to `strapd-core` and a lazily rebuilt matcher on `Vault` over values at or above the minimum length (D8)
- [x] 2.2 Merge known-value matches (boundary and selection rules) into the `tokenize` span resolution
- [x] 2.3 Add property tests: round trip and determinism still hold with a pre-filled vault; a restored value is tokenized again without its context; no match inside longer words; unselected categories are untouched; same-input repeats are tokenized; literal and emitted token syntax is preserved; an invalid longer match cannot suppress a valid shorter one
- [x] 2.4 Add matcher cases to `benches/tokenization.rs`; confirm the existing mask-path figures are unchanged and record the portable WASM per-call cost
- [x] 2.5 Run `make rust-test`, `make rust-lint`, `make wasm-build` and `make portable-wasm-test`

## 3. Gateway crate and request path

- [x] 3.1 Add `crates/gateway` (`strapd-gateway`) with platform gating so Windows builds a stub; check that the workspace builds and Windows CI still passes (D2). The native workspace, x86-64 Windows workspace, and ARM64 Windows gateway stub checked locally. The hosted Windows vault job passed on the first PR commit.
- [x] 3.2 Add the loopback listener, secret prefix, routing and the upstream client (rustls, platform verifier, `Accept-Encoding: identity`, header pass-through) (D3, D12)
- [x] 3.3 Move the scanner, D6 rules and per-string cache from the PoC into the crate, with tests outside the implementation files
- [x] 3.4 Fail closed: unknown `POST`s, malformed bodies, unsupported model-visible shapes, duplicate block discriminators, unsupported encodings and vault errors return provider-format errors without values
- [x] 3.5 Add request-path tests from the recorded fixtures: upstream bytes contain no fixture values, thinking and signatures stay byte-identical, and a second turn's prefix bytes are identical

## 4. Response path

- [x] 4.1 Move SSE restoration (D7) into the crate, with property tests: any event split restores the same as the whole text; the fast path is byte-identical
- [x] 4.2 Add non-streaming restoration and tests that compare it with the streamed result, including escaped tokens, object keys and nonempty initial blocks

## 5. Vault persistence

- [x] 5.1 Add the session vault registry with D9 keying (as decided in 1.8)
- [x] 5.2 Add the append-only encrypted log: header, sealed records, background writer, loading with torn-tail and tamper handling (D10)
- [x] 5.3 Add the install key via `keyring` (Keychain on macOS, Secret Service on Linux), with an in-memory fallback and its startup notice
- [x] 5.4 Add `sessions prune` / `sessions rm` and idle retention
- [x] 5.5 Add tests: resume after a restart restores and re-tokenizes; a tampered record is refused; files are `0600` in `0700` directories

## 6. Hardening, `run` and `serve`

- [x] 6.1 Disable core dumps on both platforms; Linux `PR_SET_DUMPABLE` and conditional `mlockall` with its warning (D11)
- [x] 6.2 Add `run -- claude`, `run -- codex` and `serve` with client routing, signal handling, exit code propagation and writer drain (D12)
- [x] 6.3 Add an audit test: no log line, error or panic message contains a fixture value

## 7. Verification and docs

- [x] 7.1 Repeat P1–P9 against the real crate; update `verification.md` with final numbers for each spec latency gate
- [x] 7.2 Get an independent correctness review of the request, response and persistence paths; resolve the findings
- [x] 7.3 Add a gateway section to `docs/usage.md` (setup per agent, what is and isn't protected, vault storage, swap and disk encryption) and a README overview line
- [x] 7.4 Rewrite the "Gateway integration" section of `docs/usage.md` so that it describes strapd's own gateway (`strapd-gateway`) rather than a generic third-party gateway. Keep the portable WASM streaming guidance as embedding notes
- [x] 7.5 Make the archived gh-49 wording generic: the `design.md` Context ("primary consumer is a Go gateway … wazero") and the `proposal.md` "main consumer is a gateway" sentence. Describe the consumer as a latency-sensitive embedding host, without changing any decisions or measurements
- [x] 7.6 Add `strapd-gateway` to release packaging and the Homebrew formula
- [x] 7.7 Remove the PoC from `experiments/`, retain the verification evidence under ignored `target/gateway-poc/`, remove the two fixture rules, and run `make rust-fmt-check`, `make rust-lint`, `make rust-test`, `make webapp-lint` and `openspec validate --strict`

## 8. Gateway review follow-up

- [x] 8.1 Protect wrapper routing, keep the Codex gateway URL in a private temporary profile, and select upstream from the active login.
- [x] 8.2 Accept Responses web-search and refusal history, reserve request literals before tokenization, and restore initial stream content and Anthropic server-tool inputs.
- [x] 8.3 Wait for install-key initialization and reject empty existing vaults.
- [x] 8.4 Match known values in one overlapping scan with boundary checks.
- [x] 8.5 Report gateway errors on standard error, document client diagnostics and vault storage, and verify the review fixes.

## 9. Pull request review and CI

- [x] 9.1 Update serde_json and fix fixed-size slice iteration for the hosted Clippy version.
- [x] 9.2 Bound accepted connections, time out idle headers, and tolerate transient accept failures.
- [x] 9.3 Require consistent session identity and reject unexpected headers in explicit headerless mode.
- [x] 9.4 Keep valid Codex prompts and option values while rejecting routing overrides.
- [x] 9.5 Report vault write and flush errors at shutdown.
- [x] 9.6 Tokenize plaintext in Codex subagent messages and preserve encrypted parts and metadata.
- [x] 9.7 Remove the inactive zbus dependency chain while preserving the Linux Secret Service backend.
- [x] 9.8 Bound memory for restored responses and SSE events before allocating expanded output.
- [x] 9.9 Time out request bodies, refuse excess connections, and release vault locks explicitly for pruning.
- [x] 9.10 Isolate the known-password property from unrelated detectors that can match generated values.
- [x] 9.11 Bound unfinished stream blocks and tool argument nesting across events.
- [x] 9.12 Apply an idle read timeout to upstream response headers and bodies.
- [x] 9.13 Warn when a Claude request includes an unscanned attachment.
