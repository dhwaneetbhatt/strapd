## Why

Vault sizes outside the binary format's limits can panic during issuance or serialization. The Windows CI job also needs to exercise the corrupt-vault check with a valid private file ACL.

## What Changes

- Return an error for vault capacity limits and keep the previous state usable.
- Run all reversible-redaction CLI tests on Windows.

## Capabilities

### Modified Capabilities

- `reversible-redaction`: Report capacity limits without panicking or publishing partial output.

## Impact

Core tokenization, CLI and portable WASM adapters, benchmarks, and Windows CI.
