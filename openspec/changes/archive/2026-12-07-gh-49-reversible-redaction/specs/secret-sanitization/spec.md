## ADDED Requirements

### Requirement: Reversible tokens are treated as redacted values
Secret sanitization SHALL treat a complete reversible token (`[NAME_N]`, as defined by reversible redaction) like an existing sanitizer placeholder. A token that forms a field value, header credential or other recognized value SHALL be left unchanged, and the value grammar SHALL consume the complete token, including its closing bracket. Mask-mode output for input without token-shaped text SHALL be unchanged.

#### Scenario: Labeled field holding a token
- **WHEN** `password=[PASSWORD_1]` is sanitized with all categories
- **THEN** the text is returned unchanged

#### Scenario: Existing outputs are preserved
- **WHEN** inputs from the existing secret sanitization test suite are sanitized
- **THEN** every output is identical to the output before this change
