//! The in-process integration tests of this crate, one binary: each module
//! is the file of that name beside this one. A file that needs a process of
//! its own is a separate `[[test]]` in `Cargo.toml`, which says why.

mod common;

mod adapter_e2e;
mod anthropic_codec;
mod anthropic_fingerprint_literals;
mod antigravity_bootstrap;
mod antigravity_build_throw;
mod antigravity_codec;
mod antigravity_decode;
mod antigravity_depth;
mod antigravity_wire;
mod body_read_tripwire;
mod custom_decode;
mod custom_vectors;
mod cut_calls;
mod decoder_errors;
mod grok_codec;
mod grok_decode;
mod grok_fingerprint;
mod http_decompress;
mod http_limits;
mod http_zstd;
mod kilo_decode;
mod kimi_decode;
mod kimi_device;
mod kimi_oauth;
mod kimi_usage;
mod muse_codec;
mod muse_decode;
mod muse_fingerprint;
mod muse_usage;
mod oauth;
mod openai_fingerprint_literals;
mod openai_lossless;
mod qoder_catalog;
mod qoder_codec;
mod qoder_decode;
mod qoder_protocol;
mod rerun_check;
mod secret_debug;
mod sse;
mod upstream_depth;
