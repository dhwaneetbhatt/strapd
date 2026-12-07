## Decision

On Windows, create the same-directory temporary file with an explicit, non-inheriting ACL granting access to the current user. Verify the new file's security descriptor before writing any vault bytes. On load, check ownership and permissions on the open handle before reading. Refuse files or filesystems whose owner-only permissions cannot be verified.

Use the Windows API only in the CLI vault adapter. Keep the binary format, Unix permission handling, and save-before-output ordering.

## Verification

Run a Windows CLI regression for safe creation and replacement, then grant Everyone read access and verify that both operations refuse the file. Run the normal checks and cross-check both Windows release targets.
