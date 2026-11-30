//! The in-process integration tests of this crate, one binary: each module
//! is the file of that name beside this one. A file that needs a process of
//! its own is a separate `[[test]]` in `Cargo.toml`, which says why.

mod common;

mod anthropic_catalog;
mod antigravity_catalog;
mod filters;
mod grok_catalog;
mod kilo_catalog;
mod kimi_catalog;
mod muse_catalog;
mod openai_catalog;
mod qoder_catalog;
mod quota_breaker_resolve;
mod rank;
