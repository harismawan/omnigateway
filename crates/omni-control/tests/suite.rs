//! The in-process integration tests of this crate, one binary: each module
//! is the file of that name beside this one. A file that needs a process of
//! its own is a separate `[[test]]` in `Cargo.toml`, which says why.

mod agent_setup;
mod body_read;
mod collation;
mod settings_postgres;
mod usage_report;
