# Gateway proof of concept

P5 passed at **1.584 µs p99**. P6 failed at **1,010.250 µs p99** against a **50 µs** gate, about **20×** the limit. The earlier run measured 1,023.542 µs. The user subsequently deferred latency optimization and requested the Codex results before production work.

The isolated crate and synthetic transcripts were moved from `experiments/gateway-poc/` to the ignored `target/gateway-poc/` directory for future measurements. The reference machine was an Apple M4 on macOS 27.2.1 (arm64), with Rust 1.97.1 and release builds. The live client was Claude Code 2.1.332, using Claude Sonnet 5.5 and the machine's existing Claude Team login. The request audit retained header names, encoding, the synthetic session ID, request sizes and fixture-value presence flags. SSE replay files contain the upstream responses from the synthetic runs.

## Live checks

| Check | Result |
|---|---|
| P1. Read, explain, edit, add key and echo URL | Passed on Team. Claude issued Read, Edit and Bash calls. The final `.env` matched all expected bytes, including the newline. All eight outgoing bodies were clear of the five audited fake values. Seven incoming requests contained one or more of them. Pro/Max remains unverified. |
| P2. Extended thinking across turns and tools | Passed. Requests sent adaptive thinking with omitted display. Four responses emitted signature deltas. Five CLI phases completed successfully with no signature errors. The replay test checks that an opaque thinking block keeps its original bytes. |
| P3. Prompt caching | Passed for this run. The eight API responses reported respectively 8,749, 9,127, 9,306, 9,713, 10,380, 10,588, 10,588 and 8,236 cache-read input tokens. The test system prompt was padded to make it cache-eligible. |
| P4. Resume and compact | Passed with one running gateway. Four invocations used `--resume` after the first. The local fixture transcript recorded a manual compaction boundary and a summary containing the restored original password. The next request had six messages, down from twelve, and its upstream body passed the fixture audit. The final reply restored the original password. The first sandboxed attempt could complete the first turn but failed to resume because it could not save a transcript to the existing Claude profile. |
| P10. Wire contract | All eight requests were `POST /v1/messages` with no `Content-Encoding`. The random base URL path prefix worked, and `x-claude-code-session-id` stayed stable through resume and compaction. Observed API headers included `authorization`, `anthropic-beta`, `anthropic-version`, `x-app`, and Stainless client metadata. The run exercised no other endpoint. |

The working live run is `fixtures/live-f2abb5eb/` relative to the PoC crate. The request JSON files are audit summaries. They do not retain raw request bodies or establish byte stability of those captured bodies. The local round-trip test independently checks byte preservation and cache stability on a synthetic request. The SSE files provide replayable response fixtures.

## Processing and loopback measurements

Timings use `Instant` in the release benchmark. P5 feeds complete recorded streams to a fresh restorer for each replay and includes event framing for each supplied frame. Standalone token events exercise a known-token hit separately. P6 measures JSON validation and scanning, warm string-cache lookup, output splicing and the snapshot copy on a 1 MiB history with 256 cached tool-output strings. P7 measures cold processing with fresh sessions. These CPU measurements exclude the provider connection, socket transfer and fixture recording. P8 compares two warm connections against the same mock HTTP server in one process.

| Check | Samples | p50 | p99 |
|---|---:|---:|---:|
| P5. Recorded SSE replay (707 events × 80) | 56,560 | 0.042 µs | 1.584 µs |
| P5. Known-token SSE event | 8,000 | 0.750 µs | 0.917 µs |
| P6. Warm 1 MiB | 2,000 | 952.500 µs | 1,010.250 µs |
| P7. New 4 KiB | 120 | 36.084 µs | 48.792 µs |
| P7. Cold 1 MiB | 120 | 6.498 ms | 6.757 ms |
| P7. Cold 4 MiB | 120 | 25.973 ms | 27.592 ms |
| P8. Mock direct | 1,000 | 35.958 µs | 69.750 µs |
| P8. Mock via gateway | 1,000 | 71.000 µs | 133.750 µs |

The 4 KiB sample cost 9.02 µs/KiB at p50 and 12.20 µs/KiB at p99. The loopback hop added 35.042 µs at p50 and 64.000 µs at p99 by subtraction of the two distributions. Criterion's quick estimates were 950–1,005 µs for the warm scanner path, 4.33–4.54 ns for the SSE fast path and 713–740 ns for a known-token SSE event.

### P9. Known-value matcher construction

The same Aho-Corasick builder and generated patterns ran natively and as a standalone portable `wasm32-wasip1` module in Wasmtime 50.0.1. Timings exclude input generation, module startup and tokenization.

| Entries | Builds per target | Native p50 / max | WASM p50 / max |
|---|---:|---:|---:|
| 1,000 | 30 | 0.647 / 0.812 ms | 0.880 / 1.132 ms |
| 10,000 | 20 | 7.114 / 8.162 ms | 9.133 / 10.481 ms |
| 100,000 | 10 | 177.981 / 263.339 ms | 211.235 / 281.374 ms |

## What the PoC disproved

- Per-string caching alone did not get close to the warm request budget. Finding and hashing cached leaves and assembling the rewritten body still consume time in proportion to the history size. The 50 µs gate remains in force.
- The independent review reproduced three known-value errors. The post-render pass can miss repeat values first detected in the same leaf, corrupt literal or newly rendered tokens, and let a boundary-invalid longer match hide a valid shorter one. Match on original text and resolve eligible spans together before rendering.
- The scanner can leave model-visible text unexamined in an unsupported container shape. Add shape checks and fail closed before forwarding.
- Streamed raw JSON fragments and decoded non-streaming tool input differ when a token uses a JSON escape or appears in an object key. Nonempty initial text blocks also require restoration. Cover these cases before adopting the response path.
- Portable construction is expensive for large vaults. The benchmark measured 211 ms at 100k patterns before request work, so matcher lifecycle needs a decision before changing the portable tokenize path.

## Reproduction

- `make -C target/gateway-poc build test` builds the isolated crate and runs three PoC regression tests.
- `python3 /Users/dhwaneet.bhatt/workspace/strapd/target/gateway-poc/demo.py live` runs the synthetic Claude Code fixture. Claude Code must be able to write just as it normally does for resume. The temporary PoC command rules were removed during implementation cleanup.
- `make -C target/gateway-poc bench` measures P5–P8 with existing SSE fixtures.
- `make -C target/gateway-poc matcher-wasm` builds the WASI matcher executable. Run its `_start` with a WASI-enabled Wasmtime host. The native executable is `target/gateway-poc/target/release/matcher`.
- `make wasm-build` rebuilt the existing browser artifact. No browser or portable production API was modified.


## Codex proof of concept

**Live functional result: pass.** Codex CLI 0.174.0 ran GPT-6.2 Sol with its existing ChatGPT login in one ephemeral session. The temporary provider profile selected HTTP/SSE and disabled request compression. The test made two JSON `GET /backend-api/codex/models` requests and five `POST /backend-api/codex/responses` requests, all HTTP 200. The live model responses omitted `Content-Type`; the gateway used the client's `Accept: text/event-stream` to handle the untyped responses. The request encoding was absent. The live payload included Responses Lite `additional_tools` and custom tool call items.

- The outbound audit found none of the five configured fake values in any model request. The fixture file matched the expected bytes after Codex read and patched it. The shell received and echoed the exact original database URL, and the final reply contained the original password and URL.
- The live event recordings show tokens split across five or six custom-tool delta events, and across five output-text delta events. The last two outgoing requests preserved one and two encrypted reasoning items, respectively, as equal JSON values. The unit test separately verifies the expected request splicing at byte level.
- The successful run is in `target/gateway-poc/fixtures/codex-da27da98/`. Two Responses tests cover synthetic request bytes and the function-argument delta and completed-response shapes. Live function calls, WebSockets, restart and resume were outside this single-turn Codex check.

### Codex processing latency

These timings exclude the provider and network. The five live model requests were 67,107–78,871 bytes and incurred **0.133–1.400 ms** of gateway request processing, with a **0.225 ms median**. The first request took 1.400 ms. The four subsequent requests ranged from 0.133 to 0.257 ms.

| Check | Samples | p50 | p99 |
|---|---:|---:|---:|
| SSE replay using a seeded fixture vault | 31,200 | 0.791 µs | 9.791 µs |
| Warm 1 MiB Responses body | 2,000 | 0.973 ms | 1.097 ms |
| Cold 1 MiB Responses body | 120 | 6.638 ms | 8.046 ms |

Criterion estimated 0.986–1.007 ms for the warm Responses scanner. The SSE replay and warm request both exceed the original 5 µs and 50 µs targets. The fixture demonstrates protocol compatibility, including encrypted reasoning and local tool calls.

The independent review found that unsupported model-visible shapes can bypass redaction, a previously clean cached leaf can bypass matching after the vault learns a value, and a literal token prefix held at a Responses delta boundary can disappear from the concatenated deltas. Function arguments still require JSON-aware restoration. The untyped SSE fallback is scoped to Responses calls that requested SSE. The PoC uses one in-memory vault and opt-in synthetic response recording. These constraints matter before supporting real user data.

Reproduce the live run with `python3 /Users/dhwaneet.bhatt/workspace/strapd/target/gateway-poc/codex_demo.py`. Run the saved fixture benchmark with `POC_CODEX_CAPTURE=fixtures/codex-da27da98 make -C target/gateway-poc bench`.

## Production gateway verification

An optimized macOS build passed the same synthetic fixtures through the real gateway with an audit relay between the gateway and each provider. The relay refused any request still containing a fixture value before forwarding it. In the Claude Code Team run, all eight model requests passed, the final file matched byte for byte, adaptive thinking and the shell tool worked, cache-read counts were positive, and resume and manual compaction completed. In the Codex ChatGPT run, all six Responses requests passed, the file matched byte for byte, and Codex returned the original password and URL. Codex used Responses HTTP/SSE and custom tool calls. The run wrapper separately passed tests of loopback arguments, unsupported-agent errors and child exit-code propagation for both clients.

| Production CPU check | Claude Code p50 / p99 | Codex p50 / p99 |
|---|---:|---:|
| Recorded SSE replay | 0.084 / 3.334 µs | 0.583 / 8.834 µs |
| Warm 1 MiB request | 0.977 / 1.303 ms | 0.967 / 1.037 ms |
| Cold 4 KiB request | 80.417 / 90.333 µs | 79.875 / 102.833 µs |
| Cold 1 MiB request | 15.253 / 16.089 ms | 15.446 / 16.203 ms |
| Cold 4 MiB request | 61.498 / 69.310 ms | 62.033 / 64.236 ms |

The new-content test used 4,096-byte bodies. Median cost was 20.10 µs/KiB for Anthropic and 19.97 µs/KiB for Responses. P5 passed for Anthropic. Responses SSE and both warm-request paths exceeded the original targets. The user deferred optimization. For the in-process mock loopback measurement, direct and gateway p50 were 64.33 µs and 130.42 µs. Their p99s were 2.496 ms and 2.573 ms, with substantial shared host scheduling variance.

The matcher benchmarks measured a warm native tokenize at around 0.43–0.50 µs for a small input with a known value. Loading the vault and tokenizing took about 39 µs at 10 entries, 530 µs at 1,000 entries and 6.02 ms at 10,000 entries. Median portable core ABI calls took 0.144 ms, 0.836 ms and 8.122 ms respectively. The Python Wasmtime component caller, including state lowering and copying, took 0.432 ms, 24.664 ms and 299.197 ms. Retaining the vault across native calls avoids rebuilding the automaton until eligible values are added. Portable calls still rebuild their matcher from state. A fresh Criterion A/B run against the repository baseline found no statistically significant change in the eight masking cases, with noisy point estimates. Known-value matching runs in the reversible tokenize path.

The independent review found issues in redirects, Response route joining, frame-length authentication, idle retention, tool JSON escapes, and incomplete Responses output. The gateway now rejects redirects, normalizes duplicate upstream path prefixes, verifies a keyed length tag before interpreting a torn record, releases idle sessions and prunes their files, preserves unneeded tool-argument escapes, and restores refusals and incomplete output. The request cache rechecks previously sent strings after learning a new value, so newly protected history can change how the provider caches that prefix.

The workspace built on macOS. The full Rust suite, Clippy, formatting, both WASM builds, portable artifact contracts, Homebrew generator test, WebApp build and lint, 351 WebApp unit tests, and 11 Chromium sanitizer flows passed. The workspace cross-checked for x86-64 Windows and the gateway stub cross-checked for ARM64 Windows. The all-targets Clippy cross-check stopped at an existing benchmark dependency that requires Windows SDK headers. Hosted Windows CI, Linux Secret Service, Pro/Max auth, live Codex restart and WebSockets remain unverified.

## Review follow-up

The release wrapper passed loopback smoke tests with installed clients and synthetic credentials against a mock upstream. Each successful run made one request. The mock received a token and the client received the original fixture value. Both clients inherited HTTP proxies without a loopback exclusion. Codex also loaded base configuration that selected another provider and enabled compression and WebSockets.

| Check | Elapsed time |
|---|---:|
| Codex with an environment API key | 574 ms |
| Codex with a saved API key | 150 ms |
| Claude Code | 457 ms |

These single-run timings include process startup and client work. The smoke test also confirmed that a Codex routing override exits before any request and that a mock HTTP 400 produces a status-only gateway diagnostic. A fresh correctness review found additional cases in managed Codex routing, replayed web-search URLs, and install-key locking across state directories. Regression tests cover the policy parser and web-search URLs. Install-key initialization now uses one lock across state directories.

## Pull request review

The first hosted CI run failed on a newer Clippy rule for fixed-size slice iteration. The Windows vault job passed. The follow-up uses fixed-size arrays and updates the locked serde_json version to 1.0.157.

Gateway regression tests check idle connection cleanup, rejection of mixed session identity, valid Codex prompts, and an error from a failed vault write during shutdown. The release wrapper still sends tokenized requests and restores values with both installed clients against a local mock.

A Codex 0.174.0 session failed when it first sent an `agent_message` from a subagent. The request and response tests use synthetic equivalents. They verify that the gateway tokenizes plaintext parts, preserves encrypted parts and metadata, and rejects unknown part types before forwarding.

The Linux dependency tree confirms that the gateway still builds the synchronous D-Bus Secret Service backend with encryption and vendoring. Enabling those features on that backend removes the inactive zbus dependency chain from the lockfile.

The gateway limits each restored response or SSE event to 64 MiB. The limit applies during restoration and final JSON serialization. Synthetic tests verify one budget across content blocks and the exact serialized boundary for nested arguments.

The loopback tests verify that an incomplete request body times out and that a full listener refuses extra connections and recovers when a slot opens. A hosted pruning test found that a vault could stay locked after its owner closed the file. The regression keeps a duplicate descriptor open and verifies that dropping the vault releases its lock.

Hosted coverage generated a password that also matched the PAN detector. The known-password boundary property now selects password redaction only. The other tests continue to exercise detector overlap.

The stream tests cover 256 active blocks, reuse after a block completes, and the 128-container tool argument limit across event boundaries.
