# nomd-core

The library behind [nomd](https://crates.io/crates/nomd), a context manager
for AI coding agents: the project's memory in SQLite instead of markdown
files, and the selection of what each message needs.

It holds the schema and migrations, the single write path (one `BEGIN
IMMEDIATE` transaction per operation, with an append-only event log), search
with accent and plural folding over FTS5, context selection within a token
budget, branch tracking and revert, integrity checks, backups and metrics.

Most users want the `nomd` binary (`cargo install nomd`). The API is not
stable before 1.0.

License: MIT OR Apache-2.0.
