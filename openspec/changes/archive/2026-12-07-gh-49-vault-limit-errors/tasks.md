## Implementation and verification

- [x] Make vault issuance and serialization fallible, and propagate the error through CLI and portable WASM.
- [x] Exercise capacity errors and rollback without gigabyte fixtures, and configure Windows CI to run the full reversible-redaction CLI suite.
- [x] Independently review the change and rerun correctness and performance checks.
