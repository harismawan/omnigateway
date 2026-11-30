//! The in-process integration tests of this crate, one binary: each module
//! is the file of that name beside this one. A file that needs a process of
//! its own is a separate `[[test]]` in `Cargo.toml`, which says why.

mod common;

mod contract;
mod credential_isolation;
mod credential_mutations;
mod day_math;
mod key_mutations;
mod limits;
mod migrate;
mod migrate_ledger;
mod model_removals;
mod oauth_pg;
mod pg_cluster_seed;
mod pg_cross_read;
mod pg_health;
mod pg_health_retry;
mod pg_migrate;
mod pg_plans;
mod pg_tls;
mod pg_writer;
mod settings;
mod settings_write;
mod snapshot_rows;
mod sqlite_build;
mod token_cas;
mod usage_reads;
