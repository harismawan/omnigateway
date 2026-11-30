//! The in-process integration tests of this crate, one binary: each module
//! is the file of that name beside this one. A file that needs a process of
//! its own is a separate `[[test]]` in `Cargo.toml`, which says why.

mod backend_snapshot;
mod buckets;
mod miss;
mod ratelimit;
mod ratelimit_ordered;
mod snapshot;
