## ADDED Requirements

### Requirement: Known vault values are tokenized wherever they occur
Tokenization SHALL replace every occurrence of a selected-category value already present in the vault with that value's token, even where no detector matches it.
- Matching SHALL compare exact bytes, the same identity used to issue tokens.
- An occurrence SHALL match only when the characters on both sides of it are not letters or digits, so that a value is not replaced inside a longer word or number.
- Values shorter than the minimum known-value length SHALL be replaced only where a detector matches them.
- Boundary and selection filtering SHALL precede overlap resolution. Where an eligible occurrence overlaps a detector match, the existing overlap rules SHALL decide the replaced range.
- Other eligible occurrences of a value detected in the current input SHALL use the same token. Literal and newly rendered tokens SHALL retain their token syntax.
- The existing round-trip, determinism and literal-token requirements SHALL continue to hold.

#### Scenario: Restored value without its original context
- **WHEN** a vault holds the password `hunter2-prod` from an earlier `DB_PASSWORD=hunter2-prod` line, and a later text says `connect using hunter2-prod`
- **THEN** the later text is tokenized as `connect using [PASSWORD_1]`

#### Scenario: Value inside a longer word
- **WHEN** a vault holds the value `hunter2-prod` and a text contains `hunter2-prod7`
- **THEN** that occurrence is not replaced as a known value

#### Scenario: Unselected category
- **WHEN** a vault holds an email address and tokenization selects only secret categories
- **THEN** occurrences of that email address are left unchanged
