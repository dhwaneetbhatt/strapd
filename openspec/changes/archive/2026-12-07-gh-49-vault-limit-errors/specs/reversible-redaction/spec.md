## ADDED Requirements

### Requirement: Vault capacity errors are recoverable
If a vault would exceed the supported encoding limits, tokenization or serialization SHALL return `Vault capacity exceeded` without including input values. Failed tokenization SHALL leave the caller's vault unchanged. The CLI SHALL leave its vault file unchanged and emit no tokenized output on such an error.

#### Scenario: Tokenization exceeds the vault capacity
- **WHEN** appending values would exceed the maximum representable vault size
- **THEN** the operation returns a capacity error and the previous assignments remain usable
