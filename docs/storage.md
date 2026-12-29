# Vault storage

The vault stores its local state in `vault.sqlite3` under the directory passed to
`vault --state` or under `vault/` in a carriage node's data directory. The
`vault status` command exposes the state as JSON for inspection. CLI options
accept both `--flag value` and unambiguous literal `--flag=value` forms (for
example, `--q=--state` for free-text queries matching a flag name). Wire
formats and signing domains are unchanged by the storage layout.

A bundle transaction updates its affected archive records and path watermarks
together. A revocation transaction updates its revocation entry, sequence
watermark, and matching redactions together. When carriage supplies a receipt,
the vault persists it in the same transaction so carriage can resume its
handoff after a restart. Unrelated archive records are untouched. Opening a
vault loads the current records into a consistent in-memory snapshot. A writer
whose snapshot became stale receives `vault_storage_conflict` and must reopen
and re-evaluate the operation. An I/O failure returns `vault_storage` and
leaves the live state unchanged.

The vault uses SQLite rollback journaling in `DELETE` mode with
`synchronous=EXTRA`. SQLite can create a `vault.sqlite3-journal` file during a
write and uses it to recover interrupted transactions. Keep that file with its
database during recovery. Take filesystem backups with the vault and carriage
processes stopped so their persisted state reflects one handoff point.

SQLite secure deletion clears the old record bytes when the vault redacts,
replaces, or removes an archive item. This covers the current database file
after commit. Older backups, filesystem snapshots, and storage media can
retain copies of previously stored bytes.

## Upgrade a JSON vault

SQLite migration supports `vault_state.json` files with `schema_version` 0 or 1.
Stop older programs using the directory, then run `vault init --state DIR` or
start carriage with the existing node directory. Read-only inspection commands
(`status`, `query`, `search`, `acl-check`, `action-list`) do not initialize or
migrate a directory. The first write-capable open imports `vault_state.json`
and commits it before removing the JSON. An interrupted import resumes on the
next open. Cleanup compares the exact source bytes against the recorded import
fingerprint and stops if a different JSON file appears alongside the database.
An operator resolving that conflict should preserve both files and determine
which state holds the latest accepted watermarks before bringing the vault back
online.

Migration retains archive records, publisher policy, ACLs, revocations, and
action journals. Unambiguous pre-hardening item keys of the form
`{origin}{path}` are converted to canonical length-prefixed storage keys during
import. Unrecognized keys or multiple entries for one canonical key stop the
import and leave the source JSON intact. Resolve the conflict before retrying. The existing origin-wide bundle watermark becomes a frozen
replay floor for that origin. This preserves the older vault's protection for
paths whose previous state was already evicted. New signed changes advance
individual path watermarks. The `max_bundle_version` field in status remains
the highest observed version per origin, while `max_path_version` shows the
path-level watermarks.

## Versioned SQLite normalization (`format_version` 1 to 2)

Earlier SQLite databases (`format_version = 1`) could hold canonical item keys
whose stored `origin` or ledger map keys (`max_bundle_version`,
`max_path_version`, `max_revocation_seq`, `legacy_bundle_version_floor`) were
not normalized to lowercase. On the first write-capable `Vault::open`, a
format-1 database runs an atomic normalization migration that lowercases stored
item origins/paths, merges any duplicate case-variant ledger keys using the
greatest watermark, and advances `format_version` to `2` while keeping
`state_schema_version = 1`. Reopening a format-2 database is a no-op. Read-only
`Vault::snapshot` normalizes format-1 databases in memory without writing to
disk.

## Admission limits

The vault keeps security watermarks and revocations for replay and recall
decisions across restarts. When a transaction would exceed a limit, it returns
`vault_capacity` and preserves the prior state. Existing entries remain
readable and edits that stay within the applicable limits can still commit.
Migration keeps existing records even if they exceed a limit. Those records
can be edited without growing them, and matching revocations can redact them.

| Record | Limit |
|---|---:|
| Bundle origins and revocation origins | 4,096 each |
| Path watermarks | 100,000 |
| Combined normalized origin and path for a new watermark | 4,096 bytes |
| Revocations | 16,384 |
| Each serialized revocation and its 20-byte `ordered_key` | 16 KiB |
| Publishers and ACL rules | 4,096 each |
| Actions | 16,384 |
| Each publisher, the ACL set, and each action, including the record key | 1 MiB each |
| Each stored archive item, including the record key | 16 MiB |
| Carriage receipt | 256 bytes |

The vault does not prune replay state automatically. Carriage runs the same
capacity checks at admission (local and inbound) and transactionally at commit:
permanent record-size violations (such as a >4,096-byte ledger key or >16 MiB
item, or an append-only revocation ledger at capacity) are rejected before
custody and removed if already queued on disk, while temporary bundle capacity
pressure remains deferred without blocking other valid updates. If a limit is
reached, inspect the applicable count or record size before resuming
publication.
