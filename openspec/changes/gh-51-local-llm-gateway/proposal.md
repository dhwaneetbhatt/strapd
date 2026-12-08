## Why

Coding agents send file contents, command output and pasted text to model providers, and secrets and PII in `.env` files, configs and logs go with them. Hooks and permission rules only cover the paths they name. A local gateway in front of the provider covers all of it, and strapd 1.6.0 already provides the tokenization and streaming restore it needs.

## What Changes

- **Proof of concept first.** A throwaway gateway runs Claude Code end to end through Anthropic Messages. It measures added latency against these targets: microseconds per streamed event and per warm turn, with cost in proportion to newly added content. The design below is provisional until the PoC results are recorded. Implementation does not start before then.
- **Core:** tokenization also replaces any value already in the vault, wherever it appears, not only where a detector finds it. A value restored into the agent's history stays protected even after the context that first revealed it is gone (for example, after compaction).
- **New binary `strapd-gateway`** in its own crate, so the CLI keeps its current dependencies:
  - Listens on loopback only, behind a random secret path prefix that changes on every run.
  - Tokenizes every string a request sends to the model and restores values in responses, fully transparently. The agent sees real values; the provider sees only tokens.
  - Leaves signed and opaque content untouched, for example thinking blocks and signatures.
  - Fails closed: a request it cannot tokenize, or an endpoint it does not know, is never forwarded.
  - Caches already-tokenized strings so that a turn costs time in proportion to its new content, not the whole history.
  - Persists each session vault as an append-only encrypted log. The key is stored once per install in the OS keystore (macOS Keychain, Linux Secret Service). Without a keystore, the vault stays in memory only.
  - `strapd-gateway run -- <agent>` starts a gateway for a single agent process and configures the agent to use it. `strapd-gateway serve` runs a long-lived gateway.
  - Disables core dumps, and on Linux locks vault memory into RAM.
- **Platforms:** macOS and Linux. Windows comes later.
- **Providers:** Anthropic Messages for Claude Code and OpenAI Responses over HTTP/SSE for Codex. Chat Completions and the Responses WebSocket transport are follow-up work.

## Capabilities

### New Capabilities
- `llm-gateway`: A local gateway that tokenizes model requests and restores model responses, persists session vaults securely, and runs agents through it.

### Modified Capabilities
- `reversible-redaction`: Tokenization replaces values already in the vault wherever they occur.

## Impact

- New crate `crates/gateway` (binary `strapd-gateway`) with an async HTTP server and client, TLS, SSE handling, an AEAD cipher and OS keystore access.
- The CLI binary's dependencies stay as they are.
- `strapd-core`'s tokenization gains a matcher for values already in the vault, which affects CLI and portable WASM tokenize output when a vault already holds values. The PoC measures the cost of building the matcher for each portable call.
- Docs: a README overview line and a gateway section in `docs/usage.md`.
- Release packaging and Homebrew need a second binary.
