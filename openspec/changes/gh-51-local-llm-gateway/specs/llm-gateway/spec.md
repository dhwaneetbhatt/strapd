## Purpose

Run coding agents through a local gateway that tokenizes secrets and PII in every model request and restores them in responses. Providers see only tokens, while agents see and write the real values.

## ADDED Requirements

### Requirement: Gateway accepts only its own local clients
The gateway SHALL listen only on a loopback address. Each start SHALL generate a random secret path prefix of at least 128 bits. A request whose path does not begin with the prefix SHALL be rejected with HTTP 404, without being forwarded and without echoing the request.
The gateway SHALL refuse connections beyond its active connection limit, enforce deadlines on HTTP headers and request bodies, and keep running after transient accept errors.

#### Scenario: Request without the prefix
- **WHEN** a local process sends `POST /v1/messages` to the gateway port without the secret prefix
- **THEN** the gateway answers 404 and sends nothing upstream

#### Scenario: Non-loopback interface
- **WHEN** the gateway is started
- **THEN** it accepts no connections on non-loopback interfaces

### Requirement: Requests are tokenized before they leave the machine
For each supported endpoint, the gateway SHALL tokenize every model-visible string in the request with the session vault and every secret and PII category selected. Model-visible strings include system prompts, message text, tool inputs, tool results and documents.
- Content that the provider signs or encrypts, such as thinking blocks, signatures and encrypted reasoning, SHALL be forwarded byte-for-byte.
- Binary payloads such as base64 image data, protocol identifiers and tool definitions SHALL be forwarded unchanged. On the first unscanned Claude attachment, the gateway SHALL warn on standard error without logging the content or URL.
- Headers, including credentials, SHALL be forwarded unchanged, except hop-by-hop headers and encodings the gateway must control in order to read the response. The gateway SHALL refuse upstream redirects so the original request cannot be retried outside the gateway.

#### Scenario: Secret file read by the agent
- **WHEN** the agent sends a tool result containing `DB_PASSWORD=hunter2-prod`
- **THEN** the upstream request contains `DB_PASSWORD=[PASSWORD_1]` and does not contain `hunter2-prod`

#### Scenario: Thinking block round trip
- **WHEN** a request repeats an earlier assistant thinking block and its signature
- **THEN** both are forwarded byte-for-byte and the provider accepts the request

### Requirement: Gateway fails closed
The gateway SHALL NOT forward a request it cannot fully tokenize. Such requests include a malformed body, an unsupported structure at a model-visible path, duplicate content block type fields, an unsupported content encoding, a vault capacity error, and a `POST` to an endpoint without a tokenization rule. It SHALL answer with an error in the provider's error format that names the reason, never a value from the request.

#### Scenario: Unknown endpoint
- **WHEN** the agent posts a body to an endpoint the gateway does not support
- **THEN** the gateway returns an error and sends nothing upstream

### Requirement: Responses are restored transparently
The gateway SHALL restore every vault token in a response, for all categories, so the agent receives original values.
- Streamed text SHALL be restored without escaping.
- Streamed tool-input JSON SHALL restore tokens in decoded string values, including tokens represented with JSON escapes, and SHALL preserve object keys. Restored values SHALL be JSON-escaped.
- Thinking content and signatures SHALL be forwarded unchanged.
- A token split across streamed events SHALL be held only until it is complete. Any held text SHALL be emitted before its content block ends.
- An event that contains no token text and no held text SHALL be forwarded byte-for-byte.
- Non-streamed responses SHALL be restored to the same result as the equivalent stream.
- The gateway SHALL bound restored output for each buffered response and each streamed event, including JSON escaping. It SHALL reject output that would exceed the size limit. It SHALL also limit the number of unfinished blocks that hold restoration state and the nesting depth of streamed tool arguments.

#### Scenario: Model writes a secret into a file
- **WHEN** the model streams a file-write tool call whose content contains `[PASSWORD_1]`, split across two events
- **THEN** the agent receives tool input in which the value is `hunter2-prod`, correctly JSON-escaped, and writes it to disk

#### Scenario: Unknown token
- **WHEN** the model emits `[PASSWORD_9]` and the vault has no such entry
- **THEN** the agent receives `[PASSWORD_9]` as written

### Requirement: Restored values stay protected on later turns
Within a session, a restored value that meets the known-value matching rules SHALL be tokenized again whenever it is sent back, including after the content that first revealed it has been removed from history. Short values or occurrences embedded in larger words continue to rely on contextual detection.

#### Scenario: Context compaction
- **WHEN** a password was tokenized from a file read, restored into the model's reply, and the file read was later removed from the agent's history
- **THEN** the reply's copy of the password is still sent upstream as its token

### Requirement: Tokenized history is stable across turns
Within a session, a string with unchanged redaction matches SHALL be sent upstream with the same tokenized bytes on later turns, so that provider prompt caching can apply. The gateway SHALL re-evaluate previously cached strings when it learns a value that could change the redaction.

#### Scenario: Cache prefix
- **WHEN** a second turn resends the first turn's messages unchanged
- **THEN** the upstream bytes for those messages are identical to the first turn's

### Requirement: Session vaults persist securely
The gateway SHALL keep one vault per session, so that a resumed session restores and protects the same values.
- By default, the gateway SHALL require a session identifier on every tokenized request. An explicitly headerless gateway SHALL reject requests with a session identifier. The gateway SHALL refuse a request that does not match the selected mode.
- A persisted vault SHALL be encrypted and authenticated with a key stored in the operating system keystore: the Keychain on macOS, the Secret Service on Linux.
- When no keystore is available, the gateway SHALL keep vaults in memory only and SHALL say so at startup.
- Vault files SHALL be private to the user.
- Sessions idle longer than the retention period SHALL be deleted, and the user SHALL be able to delete sessions on demand.
- A vault that fails authentication SHALL be refused, not used.
- On normal shutdown the gateway SHALL drain and flush pending vault writes. It SHALL report a failure with a nonzero exit status if the writer cannot finish.

#### Scenario: Resume
- **WHEN** an agent session is resumed after the gateway restarts
- **THEN** tokens from the earlier run restore to their original values and known values are tokenized

#### Scenario: Tampered vault
- **WHEN** a persisted vault file has been modified
- **THEN** the gateway refuses the session with an error and forwards nothing for it

### Requirement: Gateway never records request content
The gateway SHALL NOT write request or response bodies, vault values or credentials to logs, error messages or files other than encrypted vaults. At startup, the process SHALL disable core dumps. On Linux it SHALL lock vault memory against swapping, and SHALL warn and continue when the lock limit is reached.

#### Scenario: Idle upstream
- **WHEN** an upstream response makes no read progress for five minutes
- **THEN** the gateway fails the request or closes the started stream

#### Scenario: Upstream error
- **WHEN** the provider returns an error for a tokenized request
- **THEN** the gateway relays the error and logs at most the status code and endpoint

### Requirement: Agents run through the gateway with one command
`strapd-gateway run -- <agent> [args]` SHALL start a gateway on a free loopback port and launch the agent configured to use it. It SHALL return the agent's exit code and stop the gateway when the agent exits. `strapd-gateway serve` SHALL run a long-lived gateway and print the base URL to configure. Agents the gateway does not know how to configure SHALL be rejected with the list of supported agents.

#### Scenario: Codex Responses

- **WHEN** a user runs `strapd-gateway run -- codex` with a supported login
- **THEN** Responses requests use the local gateway over HTTP/SSE, encrypted reasoning remains opaque, and tokens in tool inputs and replies are restored

#### Scenario: Codex subagent message

- **WHEN** Codex includes an `agent_message` item in a model request
- **THEN** the gateway tokenizes plaintext message parts and preserves encrypted parts, participant identifiers, and protocol metadata

#### Scenario: Claude Code
- **WHEN** a user runs `strapd-gateway run -- claude`
- **THEN** Claude Code's model requests flow through the gateway with the user's existing login, and the command exits with Claude Code's exit code

### Requirement: Gateway adds microsecond-scale latency
On the reference machine, with an in-process mock upstream:
- Added processing per streamed event SHALL have p99 ≤ 5 µs.
- Added request processing for a 1 MiB request whose strings were all sent before in the session SHALL have p99 ≤ 50 µs.
- The cost of new content and of the first request in a resumed session SHALL be measured and documented.

#### Scenario: Warm turn
- **WHEN** a 1 MiB history is resent with only previously seen strings
- **THEN** the gateway's added request processing has p99 at or below 50 µs
