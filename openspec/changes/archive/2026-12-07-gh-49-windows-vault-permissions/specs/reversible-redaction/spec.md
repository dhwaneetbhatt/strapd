## ADDED Requirements

### Requirement: Windows CLI vault permissions are private
On Windows the CLI SHALL create vault files granting access only to the current user without inheriting directory grants. Before reading vault bytes it SHALL verify the permissions and owner on the opened file. When the permissions cannot be verified or the file grants access to others, the command SHALL fail with guidance to use an owner-only vault.

#### Scenario: Vault in a directory with inherited grants
- **WHEN** a Windows user tokenizes input into a new vault
- **THEN** the vault grants access only to that user, even if the containing directory grants access to other users

#### Scenario: Shared Windows vault
- **WHEN** another account or a group is granted access to a Windows vault
- **THEN** tokenization and detokenization refuse the vault before reading its contents
