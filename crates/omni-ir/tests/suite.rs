//! The in-process integration tests of this crate, one binary: each module
//! is the file of that name beside this one. A file that needs a process of
//! its own is a separate `[[test]]` in `Cargo.toml`, which says why.

mod js_semantics;
mod jsjson_vectors;
mod json_writes;
mod number_tostring;
mod public_json_boundary;
mod stream_collect;
mod text;
