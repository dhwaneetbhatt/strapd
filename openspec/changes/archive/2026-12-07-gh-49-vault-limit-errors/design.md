## Decision

Return a recoverable capacity error from native tokenization and vault serialization. Check cumulative values, slot and reservation counts, and encoded length before adding entries. Roll back assignments and reservations from a failed tokenization call without copying the prior vault.

The CLI and portable WASM already have error channels. Propagate the error without writing output or saving changed state. Keep the binary format and WIT interface.

## Verification

Exercise arithmetic and rollback at synthetic format limits without allocating gigabytes. Rebuild the portable contracts, compare benchmark results, and run all reversible-redaction CLI tests on Windows with the corrupt fixture created through the CLI.
