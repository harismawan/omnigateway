//! The in-process integration tests of this crate, one binary: each module
//! is the file of that name beside this one. A file that needs a process of
//! its own is a separate `[[test]]` in `Cargo.toml`, which says why.

mod common;

mod a10_routes;
mod body_capture;
mod capture_wiring;
mod connection_reuse;
mod dispatch;
mod dispatch_size;
mod guardrail;
mod http1_flush;
mod key_identity;
mod layout;
mod lazy_streams;
mod maintenance_queue;
mod preseed;
mod rerun_check;
mod rtk;
mod screening_dispatch;
mod server;
mod shared_refresh_lock;
mod smart_routing;
mod static_paths;
mod stream_codec;
mod stream_pure;
mod transparent_huge_pages;
