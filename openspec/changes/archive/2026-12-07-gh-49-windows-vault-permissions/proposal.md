## Why

Windows vault files currently inherit their directory's permissions, which can expose saved secrets and PII in shared directories.

## What Changes

- Create Windows vault files with an owner-only ACL.
- Refuse to load a Windows vault if its permissions are shared or cannot be verified.

## Capabilities

### Modified Capabilities

- `reversible-redaction`: Require private Windows CLI vault files.

## Impact

Windows CLI vault creation and loading, the usage guide, and a Windows CI regression test.
