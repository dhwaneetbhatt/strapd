# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [v1.6.1] - 2026-12-14

### gateway

- feat: add a local LLM gateway with reversible redaction for Claude Code and Codex on macOS and Linux (#52)

### browser extension

- chore: bump Strapd Guard to `0.1.1`
- fix: keep protected pages responsive when pasting large multi-line text (#53)
- fix: let site editors handle the text selected by Strapd Guard, preserving site-specific paste behavior when supported

## [v1.6.0] - 2026-12-07

### core

- feat: add line diff with intra-line change emphasis and unified patch rendering, sub-millisecond on 10 MB inputs with localized changes
- feat: tokenize secrets and PII into reversible tokens with a versioned vault that restores the original text byte-for-byte, including streamed text

### cli

- feat: add `strapd text diff` with unified and side-by-side output, git colours and `--exit-code`
- feat: add `strapd sanitize all` and `--tokenize` / `--detokenize` modes for `sanitize all`, `sanitize pii`, and `sanitize secrets`, with private vault files and streaming restoration

### wasm

- feat: expose text diff from the browser module and the portable WIT package
- feat: expose stateless `tokenize` and streaming `detokenize` in the portable WIT package (`strapd:tools@0.3.0`)

### documentation

- docs: document reversible redaction, vault handling, streaming and gateway integration

### webapp

- feat: add Text Diff tool with red/green deltas, unified/split views and copy-as-patch

## [v1.5.1] - 2026-11-16

### core

- feat: expose PII detections with category and UTF-8 byte ranges
- fix: tighten payment-card recognition and labelled numeric PII matching

### wasm

- feat: add a generic WIT-based portable library with WASI core and component artifacts
- chore: remove the unused browser `web-sys` dependency

### documentation

- docs: simplify the usage guide and add practical CLI, browser and Python WASM examples

## [v1.5.0] - 2026-11-13

### cli

- feat: sample JSON arrays recursively with seeded results and optional metadata
- feat: sanitize secrets and mask or pseudonymize PII locally
- fix: unify fallible, non-blocking input handling
- chore: update ctutils and rustix to address Rust security advisories

### webapp

- feat: add JSON sampling and secret and PII sanitization tools and Pipe operations
- fix: improve mobile Pipes and navigation
- chore: update development dependencies to address security advisories

## [v1.4.0] - 2026-10-03

### cli

- feat: add offline JWT decoding, header and payload extraction, expiration analysis, HMAC verification, and HS256/HS384/HS512 signing

### webapp

- feat: add JWT inspector, verifier, and signer tools with reusable Pipe operations
- feat: redesign the CLI guide with real composable commands, Homebrew-first installation, responsive sections, and page-specific SEO metadata
- feat: add reusable local Pipes for chaining tools with frozen configuration
- feat: add syntax highlighter for data format tools
- feat: add Progressive Web App (PWA) support
- feat: add file upload and download support for data format tools
- feat: add support to show tools based on frequency and recency

## [v1.3.0] - 2026-01-21

### cli

- feat: mathematical expression evaluator as foundation for unit conversions
  - CLI command: `strapd calc <expression>`
- feat: unit conversions for Length, Temperature, Time, Data Size
  - CLI command: `strapd convert ""<value> <from_unit> <to_unit>"`
- chore: Updated README.md with Homebrew installation instructions

### webapp

- feat: added unit conversion tool for Length, Temperature, Time, Data Size
- feat: favourite and pin tools in webapp

## [v1.2.0] - 2025-12-30

### cli

- feat: add support for bidirectional XML ⇄ JSON format conversion.

### webapp

- feat: add XML ⇄ JSON format conversion tool.
- fix: fix styling issues in webapp for better user experience.

## [v1.1.2] - 2025-12-26

### webapp

- fix: timestamp converter milliseconds toggle now properly scales value to maintain same time point

## [v1.1.1] - 2025-12-24

### webapp

- feat: improved user experience and fix styling issues in tools.

## [v1.1.0] - 2025-12-24

### cli

- feat: `strapd random string` supports custom charset.

### core

- **Breaking**: `strapd_core::random::string()` now takes `count` and returns `Result<Vec<String>, String>`.

### webapp

- feat: random string generation with custom charset option.
- fix: URL state was not preserved for random string tool.

## [v1.0.0] - 2025-12-23

- Initial release.
- Core features:
  - **String**: case conversions, analysis, transform, whitespace tools
  - **Identifiers**: UUID v4/v7, ULID
  - **Encoding**: Base64, URL, Hex (encode/decode)
  - **Data Formatting**: JSON/YAML/XML beautify/minify, SQL beautify, JSON key sorting
  - **Format Conversion**: YAML ⇄ JSON
  - **Security**: Hash (MD5/SHA-1/SHA-256/SHA-512), HMAC (SHA-256/512)
  - **Random**: numbers and strings
  - **Date/Time**: Unix timestamps, ISO 8601
- CLI: Fast offline tool mirroring core functionality.
- WASM: Bindings for webapp with consistent behavior.
- Webapp: React + TypeScript frontend using WASM module.
