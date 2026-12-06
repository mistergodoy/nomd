# nomd-core

The library behind [nomd](https://crates.io/crates/nomd): work tracking for AI
coding agents in SQLite instead of markdown files.

It holds the schema and migrations, the single write path (one `BEGIN
IMMEDIATE` transaction per operation, with an append-only event log), search
with accent and plural folding over FTS5, context selection within a token
budget, branch tracking and revert, integrity checks, backups and metrics.

Most users want the `nomd` binary (`cargo install nomd`). The API is not
stable before 1.0.

License: MIT OR Apache-2.0.
