# Security and privacy

VM file operations use `cap-std` directory handles with workspace-relative UTF-8
paths, a 4 MiB per-file limit, bounded traversal and symlink rejection. Default
`tracejit check` and `tracejit_check` use these native readers. The release
preset reads Git state using repository-local Git configuration and refuses
repositories with configured Git filters or submodules.

The CLI, native Gate, and default MCP check tool append run metadata to a local
per-user history file. Records include the canonical workspace path when
available, UTC time, source, mode, outcome, elapsed time, and static failed
check IDs. The adapters retain diagnostics, literal rule text, and raw arguments
only in their ordinary execution paths. The history file and its location stay
local to the host, and `tracejit stats` reads it for the local summary.

The experimental runtime uses `gix` to discover and verify the Git worktree root.
SQLite opens the configured local data store. Private master keys are generated using the
operating system CSPRNG, stored separately from the database, and protected by
mode `0600` on Unix or a current-user-only DACL on Windows. The key directory is
mode `0700` on Unix. Fingerprint HMAC and trace encryption keys use HKDF-SHA256
with distinct versioned purposes.

SQLite does not intentionally store raw manifests, tool output or checkpoint
file contents. Fingerprints are keyed HMAC values; telemetry uses session HMACs,
ticket short prefixes and redacted bounded previews. Schema-less `params` must
not include secrets: return values are intended for the host and are not a
public safe-to-publish channel. Do not put credentials in declarative CI rules.

Key rotation publishes the new key before atomically replacing the `active`
pointer. It preserves old key files for historical HMAC operations and trace
decryption. New trace writes read the current active ID from disk.
Tickets bound to a missing key fail closed; raw fingerprints are not fabricated.
File deletion, memory zeroization and SQLite cleanup reduce residual risk but do
not guarantee physical erasure on all storage media.

Gate 2 trace payloads are recursively redacted before in-memory processing or
encrypted storage. The explicitly enabled `scan --store` writes ciphertext
under `compile-traces` and uses the separate `keys` directory in the same data
root. Each trace uses AES-256-GCM and a fresh 96-bit nonce. The trace ID, key ID,
and expiry are authenticated associated data. `TraceVault::open_ephemeral` and
`open_with_key` also support memory-only session keys.

`traces` lists authenticated, unexpired summaries in trace-ID order. Expired
envelopes are filtered and cleaned up on access. Malformed, unreadable, and
unauthenticated envelopes are skipped with aggregate diagnostics on stderr.
Legacy envelopes written with a process-only key are unreadable by the
persistent vault. Trace TTL defaults to 15 minutes and is capped at 24 hours.
TTL cleanup is opportunistic, and the keyring retains historical keys.
Redaction reduces disclosure risk. Free-form logs may still contain sensitive
data.

The recovery read-set, glob set and Git status checks reduce stale-reuse risk;
they do not remove TOCTOU. Hosts must not modify the workspace during recovery,
but this is a collaborative protocol rule, not enforced isolation. A leaked
ticket may expose workspace summaries to its bound live session only; ticket ids
are not cross-session public credentials.

