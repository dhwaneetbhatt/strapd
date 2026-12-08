## Context

See proposal.md (Why) and the specs for requirements. This design is **provisional**: task group 1 is a proof of concept (PoC) whose measurements can change any decision below. Decisions the PoC must confirm are marked **[PoC]**.

**Current state:**
- `strapd-core` exposes `tokenize(input, selection, &mut Vault)`, whole-text `detokenize`, and a streaming `Restorer` that holds back at most one partial token of 25 bytes or less.
- Tokens are ASCII and need no JSON escaping, so they pass through any JSON nesting unchanged.
- The CLI is a small synchronous binary (clap, serde_json, copypasta). Workspace members are `crates/*`, and Windows CI builds the workspace.

**Measured costs from 1.6.0 (Apple M4) that drive this design:**
- Tokenizing costs 5–9 ms per MiB (`verification.md` of gh-49).
- Restoring runs at 1–2 GiB/s; a streaming push has p99 0.33 µs for 16-byte chunks.

**Implications:**
- Claude Code resends the whole history, 0.5–4 MB, on every turn. Re-tokenizing it each time would add milliseconds per turn, so meeting the microsecond budget requires tokenizing each string once per session.
- The response path is already fast enough. The remaining work there is event parsing.

## Goals / Non-Goals

**Goals:**
- Turn cost depends on what is new in the turn, not on history length.
- Upstream bytes for content already sent are identical on every turn, so provider prompt caching keeps working.
- The gateway is independent of the CLI binary.

**Non-Goals:**
- Chat Completions, Bedrock, Vertex and Responses WebSockets.
- Windows.
- Stopping a model from exfiltrating restored values. Restoration is fully transparent; the agent's own permissions govern what it executes.
- Protecting the agent's own transcripts and memory, which hold real values by design.
- Encrypting values in memory; see D11.
- HTTP/2 or TLS between the agent and the gateway (loopback only).

## Decisions

### D1. Proof of concept before implementation

The PoC lives in an untracked `experiments/gateway-poc/` directory, following the gh-49 precedent. It is deleted at the end of the change, and code that proves itself may be moved into `crates/gateway`. It implements only these parts:
- the Anthropic `/v1/messages` path (streaming and non-streaming) with the scanner from D5,
- the per-string cache from D4 and the SSE restorer from D7,
- a known-value pass written as a gateway-side prototype of D8,
- an in-memory vault.

It must show:

| # | Check | Gate |
|---|---|---|
| P1 | Real Claude Code session against the live API: read a fixture `.env` of fake secrets, explain it, edit one value, add a key, echo a DB URL in Bash. Captured upstream bodies contain no fixture value; the files on disk are byte-exact. | pass/fail |
| P2 | Extended thinking on, three or more turns, and a tool loop: no signature errors | pass/fail |
| P3 | `cache_read_input_tokens > 0` from turn 2 onward | pass/fail |
| P4 | `--resume` and `/compact`: a restored value is re-tokenized after compaction | pass/fail |
| P5 | Added processing per SSE event, against an in-process mock upstream | p99 ≤ 5 µs |
| P6 | Added request processing, 1 MiB body, all strings already cached | p99 ≤ 50 µs |
| P7 | New-content cost (µs/KB) and cold 1 MiB / 4 MiB request | report |
| P8 | Loopback hop overhead compared with going directly to the mock | report |
| P9 | Building the known-value matcher at 1k / 10k / 100k entries, native and portable WASM | report |
| P10 | What Claude Code actually sends: endpoints, `Content-Encoding`, session-identifying headers, whether the session id survives `--resume`, and whether a base URL with a path prefix works | report |

The [PoC results](verification.md) cover Claude Code and Codex. Claude Code passed P5 and missed P6. Codex completed the fixture on Responses HTTP/SSE and missed both latency targets. The warm request still scans, hashes, and copies bytes in proportion to history size. The user deferred performance optimization and requested the Codex results before group 2. The documented latency targets remain open. A follow-up experiment should measure validation, hashing, and splicing independently on the same fixture, then measure the complete request path again.

### D2. A separate crate and binary

`crates/gateway` builds `strapd-gateway` and depends on `strapd-core` natively.
- It pulls in tokio, hyper 1.x (server and client), rustls with the platform certificate verifier (so corporate TLS interception roots work), `keyring`, and `chacha20poly1305`.
- The CLI's dependencies stay unchanged.
- The crate compiles to an empty `main` that reports "unsupported platform" on Windows, so workspace builds and Windows CI keep passing.

**Rejected:** a `strapd gateway` subcommand. It would add an async runtime and TLS to every CLI install.

### D3. Request handling pipeline

```
recv body ─► check prefix ─► route ─► decode encoding ─► scan + splice (D5)
                                                            │ per string leaf
                                                            ▼
                                                 cache hit? ─yes─► cached bytes
                                                     │no
                                                     ▼
                                    unescape ─► tokenize (+known values) ─► escape
                                                     │
                                         vault grew? ─► append to log (D10)
                                                            ▼
                                                   forward upstream
```

- The gateway sends upstream `Accept-Encoding: identity` so that the SSE events it parses are plain text.
- Claude Code 2.1.332 sent eight requests with no `Content-Encoding` header. Start with absent or identity encoding and reject other encodings. Add decompression when a supported client requires it.

### D4. The unit of tokenization is one JSON string, cached per session

Each model-visible JSON string leaf is tokenized on its own.
- **Cache:** a 128-bit keyed hash of the leaf's raw (still escaped) bytes maps to its upstream bytes. If the leaf has no matches, the cache stores an "unchanged" marker, which is the common case.
- **Why one string at a time:**
  - The output then depends only on the string and the vault at first sight, so it can be cached.
  - The upstream bytes stay identical across turns (prompt caching).
  - The cost scales with new content.
- **Trade-off:** detection loses context that spans two strings, for example a label at the end of one text block and its value at the start of the next. That is rare in agent traffic, where whole tool results and whole messages are single strings.
- **Cache invalidation.** Recheck cached strings when the vault learns a value. The same text can recur as newly restored output, so the gateway prioritizes protecting the newly known value over preserving those upstream bytes. History which still has the same matches keeps the same bytes.
- **Rejected:** re-tokenizing the whole history each turn (milliseconds per turn, and unstable bytes after the vault grows), and caching by message index (clients reorder and remove messages).

### D5. Byte-splicing scanner, never serialize the request again

A single-pass scanner walks the request JSON:
- It tracks just enough path to apply the endpoint rules in D6.
- It copies untouched spans byte for byte, rewriting only the leaves that changed.

**Rejected:** a `serde_json::Value` round trip. It costs milliseconds per MiB, and it renormalizes numbers, escapes and whitespace, which changes upstream bytes and breaks prompt caching even when nothing was tokenized.

### D6. Anthropic Messages rules

| Location | Treatment |
|---|---|
| `system` (string or `text` blocks), message `content` strings, `text.text`, `tool_result.content` (string or blocks), document text sources | tokenize |
| `tool_use.input`: every string value, recursively (object keys unchanged) | tokenize |
| `thinking.thinking`, `thinking.signature`, `redacted_thinking.data`, base64 `source.data`, `id`, `tool_use_id`, `type`, `role`, `tool_use.name`, `cache_control` | forward unchanged |
| Top-level fields other than `system` and `messages` (`model`, `metadata`, `tools`, `tool_choice`, `thinking`, …) | forward unchanged |
| An unknown content block type | tokenize every string value except `type` |

Endpoints:
- `/v1/messages` and `/v1/messages/count_tokens` use these rules.
- `GET`s without a body pass through.
- Any other `POST` fails closed. P10 lists what Claude Code actually calls.

Validate the expected types for model-visible containers before applying these rules. Reject unsupported shapes and duplicate block discriminators. Thinking text in the history contains only tokens because it is never restored (D7). Forwarding it unchanged is therefore both safe and required for signature checks.

Responses uses the same scanner over `instructions`, message text, tool output, and custom tool inputs. For function-call arguments, inspect decoded string values inside the encoded JSON. Preserve protocol IDs, tool definitions, encrypted reasoning and compaction items. The Codex wrapper selects Responses HTTP/SSE and disables compression. Reject unknown POST routes and upstream redirects.

### D7. SSE restoration

Each SSE event is handled as follows:
- **Fast path.** If the event's `data` has no `[` (found with `memchr`) and its block has no held carry, the event is forwarded byte for byte.
- **Otherwise** the small event JSON is parsed. Each content block index keeps its own `Restorer`:
  - `text_delta.text`: `Escape::None`
  - `input_json_delta.partial_json`: `Escape::Json` (the fragment is JSON text, and tokens can only sit inside its strings)
  - `thinking_delta`, `signature_delta`: unchanged
- **Block end.** On `content_block_stop`, any held carry is emitted as one extra delta event of the same kind, just before the stop event.
- **Non-streaming responses** go through the D5 scanner in restore mode over `content[].text` and the string values of `tool_use.input`.
- The prototype's raw fragment replacement is insufficient. The streaming path must recognize JSON value strings across fragment boundaries, including tokens encoded with JSON escapes, and preserve object keys. Include nonempty initial text blocks in the equivalence checks.

### D8. Known-value matching in core

- The vault keeps an Aho-Corasick automaton (a new `aho-corasick` dependency) over its values that meet the minimum length. It is rebuilt lazily when entries were added since the last build.
- Find candidates on the original text, including other boundary-valid occurrences of values detected in the current leaf. Filter boundaries and selected categories before overlap resolution. Protect literal token spans and perform one rendering pass so emitted tokens cannot be matched as raw values. The PoC's post-render pass failed these invariants.
- The minimum length starts at **8 bytes** **[PoC]**: long enough to skip `admin`/`root`, short enough to keep most API keys, emails and IPs.
- P9 measured portable matcher construction at 0.88 ms for 1k values and 211 ms for 100k values before tokenization. Set the portable matcher lifecycle in a follow-up design before committing to a per-call rebuild.

**Rejected:** gateway-only matching. It would make CLI and WASM tokenize behave differently from the gateway for the same vault.

### D9. Session identity

Use `session-id` for Codex and `x-claude-code-session-id` for Claude Code. The same ID appeared on all eight live requests across `--resume` and `/compact`. If the header is absent, `run` keys the vault by the canonical project directory and takes an advisory file lock. Concurrent sessions in the same project then share one vault, under a mutex in-process and serialized across processes by the lock. `serve` without a session id uses one vault per gateway process, in memory only.

### D10. Persistence: an append-only encrypted log

- **Location:** one file per session under `~/Library/Application Support/strapd-gateway/sessions/` (macOS) or `$XDG_STATE_HOME/strapd-gateway/sessions/` (Linux). Files are `0600` inside a `0700` directory, and the name is a hash of the session id.
- **Format:**
  - A header holds magic, version and a random 16-byte file id.
  - Each record holds the vault entries and reservations added by one request, sealed with XChaCha20-Poly1305: a random 24-byte nonce, with AAD = file id plus record sequence number.
  - A keyed frame tag authenticates each record length before it is used. The session name, file ID and record sequence are authenticated. A torn final frame is dropped; any other authentication failure refuses the session. Removing a complete suffix cannot be distinguished from a shorter valid log without storing a trusted sequence elsewhere.
- **Key:** 32 random bytes per install, stored in the Keychain on macOS or the Secret Service on Linux through `keyring`. If no keystore is available, the vault stays in memory only, with a startup notice.
- **Writes** go to a background writer task with no `fsync` on the request path; the writer flushes at shutdown. A crash can lose the latest records (see Risks).
- **Retention:** 7 days idle by default; `strapd-gateway sessions prune` and `sessions rm` delete sessions on demand.
- **Rejected:**
  - Rewriting the whole vault each turn: O(vault) work per turn.
  - Storing the blob itself in the keystore: keystores are meant for small secrets.
  - One key per session: decided per install with the user.

### D11. Process hardening

- At startup, on both platforms, `setrlimit(RLIMIT_CORE, 0)`. On Linux, also `prctl(PR_SET_DUMPABLE, 0)`.
- On Linux, `mlockall(MCL_CURRENT | MCL_FUTURE)` only when `RLIMIT_MEMLOCK` is at least 512 MiB or unlimited. Otherwise the gateway warns that swap should be encrypted. Locking with a small limit makes later allocations fail.
- No in-memory encryption: request buffers, the matcher and the agent itself all hold plaintext. Swap risk is documented as the job of disk encryption; macOS swap is always encrypted.

### D12. `run` and `serve`

- `run -- claude` binds `127.0.0.1:0` and sets `ANTHROPIC_BASE_URL=http://127.0.0.1:<port>/<prefix>` for the child.
- The wrapper adds `127.0.0.1` to the child process's proxy exclusions for both providers.
- If `ANTHROPIC_BASE_URL` was already set, the gateway uses it as its upstream (chaining); otherwise upstream is `https://api.anthropic.com`.
- While the child runs, the wrapper ignores `SIGINT` and `SIGQUIT`, which the interactive TUI shares through the process group. It exits with the child's status and drains the vault writer.
- `run -- codex` sets the Responses provider and loopback URL in a private temporary Codex profile. It refuses arguments that can replace or bypass that route. With ChatGPT login it uses the ChatGPT Codex backend. With an environment or saved API key it uses the OpenAI API or the configured `OPENAI_BASE_URL`.
- The wrapper checks Codex startup requirements and stops if managed policy can override its route. It disables request compression and the TUI's alternate Cloud backend.

### D13. Measurement method

- The gateway records `Instant` deltas around its own processing (scanner, cache, tokenize, SSE handling). Network time is excluded.
- A test-only flag prints histograms when the gateway shuts down.
- Criterion benches cover the scanner, cache hits and SSE events.
- An in-process mock upstream replays recorded Claude Code SSE transcripts that use fake secrets.
- Timings against the live API are used for correctness only.

## Risks / Trade-offs

- **[Protocol drift]:** new block types or endpoints. → Unknown blocks are tokenized everywhere except `type`; unknown `POST`s fail closed with a clear message naming the endpoint.
- **[Detection misses and context across strings]:** a missed value goes upstream in the clear. → It is the same detector as the CLI. Known-value matching catches every later copy once the value is in the vault.
- **[False positives hide text from the model]:** → The round trip is exact, so files are never corrupted; the model only reasons over a token instead of the value.
- **[Crash before the log is written]:** values tokenized in the last moments may be missing after a restart. Their tokens then pass through unrestored, and their raw copies rely on detection. → The window is a few milliseconds. Records are written in arrival order.
- **[Vault and cache growth]:** both grow with the unique values and unique strings seen in a session. → The cache holds a hash and a short value per string and lives in memory only; the vault is measured in KB to MB (see exploration). Size is reported at shutdown, and the gateway warns above a cap.
- **[Keychain prompts]:** rebuilt or unsigned binaries may trigger macOS access prompts. → Documented; release builds are signed consistently.
- **[Subscription logins through a proxy]:** depend on headers being forwarded unchanged. → P1 passed with a Team login. Pro/Max remains to be verified.

## Migration Plan

The change is additive: a new binary plus a core matcher. When the vault is empty the matcher does nothing, so existing CLI round trips are unaffected; with a non-empty vault, tokenize output can change only by replacing known values, as specified. Rollback means removing the crate and reverting the matcher. Session logs are the user's files and are versioned by their magic header.

## Open Questions

- The exact retention default (7 days) and the size warning threshold. These are tunable without changing behavior contracts.
