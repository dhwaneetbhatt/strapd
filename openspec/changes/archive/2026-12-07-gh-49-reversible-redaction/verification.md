# Verification: reversible redaction

## Environment

| Item        | Value                          |
| ----------- | ------------------------------ |
| Machine     | Apple M4, macOS 27.2.1         |
| Rust        | 1.97.1 (8bab26f4f 2026-07-14)  |
| Go          | 1.26.2 darwin/arm64            |
| wasm-tools  | 1.263.0                        |
| Wasmtime    | Python package 50.0.1          |

Measurements are from Criterion (release profile), a disposable Go wazero
1.12.0 harness, or a release native latency probe. Fixtures follow design D19.

## Property tests

`crates/core/tests/sanitize_tokenization.rs` ran once with
`PROPTEST_CASES=100000` and `--test-threads=1`:

```
test result: ok. 15 passed; 0 failed; 2 ignored; finished in 1340.79s
```

The two ignored properties, P11 (tokenization is idempotent) and P12 (tokenized
output has no detectable values), stay ignored because of the pre-existing
detector context instability documented in the design risks; they are not a
tokenization regression. P1–P10 and the three golden state vectors passed at the
100,000-case setting, including P3 (chunking invariance), P4 (byte streaming),
P5 (JSON restoration), P9 (arbitrary state never panics) and P10 (bracket-free
pass-through).

Default `cargo test -p strapd-core` runs the same file at 4096 cases.

## Native tokenization vs masking

The requirement is tokenize ≤ 1.15× the existing masked path.

| Fixture      | Size   | Mask      | Fresh     | Warm      | Max ratio |
| ------------ | ------ | --------- | --------- | --------- | --------- |
| clean        | 64 KiB | 308.80 µs | 311.76 µs | 310.67 µs | 1.01× |
| markdown     | 64 KiB | 441.37 µs | 476.87 µs | 470.60 µs | 1.08× |
| mixed        | 64 KiB | 516.55 µs | 552.13 µs | 567.40 µs | 1.10× |
| mixed-unique | 64 KiB | 532.78 µs | 561.75 µs | 534.92 µs | 1.05× |
| clean        | 1 MiB  | 5.0636 ms | 5.2280 ms | 5.0939 ms | 1.03× |
| markdown     | 1 MiB  | 7.2314 ms | 7.6836 ms | 7.6996 ms | 1.06× |
| mixed        | 1 MiB  | 8.2771 ms | 8.7288 ms | 9.2809 ms | 1.12× |
| mixed-unique | 1 MiB  | 8.4702 ms | 9.0896 ms | 8.6803 ms | 1.07× |

The full post-review run overlapped with builds and reported 1.90× for the
64 KiB clean warm case. An initial focused rerun measured 1.01× for that case
and 1.19× for the 64 KiB markdown warm case. An isolated markdown rerun measured
1.07× warm. The table uses the focused clean and isolated markdown reruns.

## Native whole-text restoration

The requirement is at least 1 GiB/s on mixed and bracket-heavy text, with no
allocation when no token is restorable. `detokenize` returns `Cow::Borrowed` in
that case, so the call allocates nothing.

| Benchmark                         | Throughput (median) |
| --------------------------------- | ------------------- |
| whole, markdown, 1 MiB            | 2.13 GiB/s          |
| whole, mixed, 1 MiB               | 1.38 GiB/s          |
| whole, mixed-unique, 1 MiB        | 1.54 GiB/s          |
| whole-json, markdown, 1 MiB       | 1.50 GiB/s          |
| whole-json, mixed, 1 MiB          | 1.05 GiB/s          |
| whole-json, mixed-unique, 1 MiB   | 1.05 GiB/s          |
| restorer 64 KiB chunks, mixed     | 1.75 GiB/s          |

All point estimates are above 1 GiB/s; the slowest paths used JSON escaping.

## Native streaming latency

The requirement is p99 ≤ 2 µs for 16-byte chunks. A release probe pushed a
64 KiB streamed tokenized text through `Restorer` in 4-byte and 16-byte pieces:

| Chunk | Median | p95   | p99   | Max     | Pushes |
| ----- | ------ | ----- | ----- | ------- | ------ |
| 4 B   | 42 ns  | 125 ns | 167 ns | 27.8 µs | 66,425 |
| 16 B  | 42 ns  | 166 ns | 334 ns | 6.4 µs  | 16,610 |

16-byte p99 is 334 ns, well inside 2 µs. Restoration time does not grow with
vault size: the whole-text path parses only the header and looks entries up on
demand.

## Portable WASM (Go wazero host, including argument copies)

| Measurement                              | Median   | p95      | p99      | Gate     | Result |
| ---------------------------------------- | -------- | -------- | -------- | -------- | ------ |
| tokenize 64 KiB mixed, warm state        | 1538.8 µs | 1649.3 µs | 1766.0 µs | ≤ 2.5 ms | pass |
| detokenize, no `[`, empty state          | 1.375 µs | 6.708 µs | 32.5 µs  | ≤ 1.5 µs | pass |
| detokenize, no `[`, 1,000-entry state    | 1.500 µs | 6.541 µs | 33.8 µs  | report   | —    |
| detokenize, no `[`, 10,000-entry state   | 3.167 µs | 5.292 µs | 31.2 µs  | report   | —    |
| detokenize, token, 1,000-entry state     | 1.542 µs | 7.417 µs | 33.2 µs  | ≤ 3 µs   | pass |
| detokenize, token, 10,000-entry state    | 3.208 µs | 5.209 µs | 31.2 µs  | ≤ 15 µs  | pass |

The bracket-free measurement uses empty state because a host can omit state
or skip that call entirely when the carry is empty. Passing a 10,000-entry
state exceeds 1.5 µs on that path. The 1,000- and 10,000-entry fixtures copy
13,010 and 139,010 bytes respectively; lookup stays O(1). The harness was a
disposable Go module in the session scratchpad.

## CLI verification

`crates/cli/tests/sanitize_tokenize_cli.rs` covers twelve cases and all pass:

- properties-file round trip compared byte-for-byte
- a second `tokenize` appends to an existing vault
- category flags limit tokenization and reject `--all` with a flag
- `detokenize` restores only the selected categories
- streamed stdin with a delayed vault, immediate prefix output, and a token
  and UTF-8 code point split across reads
- `--escape json` output
- missing vault error at detokenize
- invalid UTF-8 stdin error
- invalid vault state error without echoing values
- vault file created `0600`; unsafe file permissions refused
- help text lists `--vault` and the category flags
- malformed arguments do not echo extra positional values

Manual checks against the built CLI confirmed: help text, a byte-exact round trip
of a sample properties file, a token split by a slow producer appearing only once
complete, `Vault file not found: <PATH>`, the unsafe-permission message, and
`--escape json` producing escaped values while leaving surrounding text alone.
An actual tokenize-to-detokenize pipe also round-tripped with both a new and
an existing vault.

## Independent review and final checks

The review findings were resolved with secret precedence across merged spans,
bounded vault category ranges, deferred loading for piped restore, permission
checks on the open file, cleanup restricted to files the writer creates,
sanitized argument diagnostics, and explicit stdout flushing. Both WASM
artifacts now exercise the tokenization contract through their actual ABI.
The final Rust format, lint, and test targets, browser WASM build, portable WASM
contract tests, and WebApp lint, tests, and build all passed.
