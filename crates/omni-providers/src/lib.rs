//! Provider codecs, the SSE parser and the order-preserving outbound HTTP client.
//!
//! - [`http`]: the keep-alive HTTP/1.1 client writing headers exactly as
//!   `node:http` does.
//! - [`sse`]: the incremental SSE parser.
//! - [`codec`] and [`adapter`]: the provider codec contract and its host,
//!   with [`http_error`] classifying failed responses.
//! - [`custom`]: the custom OpenAI-compatible provider.

pub mod adapter;
pub mod agent_identity;
pub mod anthropic;
pub mod antigravity;
pub mod codec;
pub mod custom;
pub mod grok;
mod header_order;
pub mod http;
pub mod http_error;
pub mod kilo;
pub mod kimi;
pub mod muse;
pub mod oauth;
pub mod openai;
pub mod qoder;
pub mod response_format;
pub mod sse;
pub mod system;
pub mod tool_result_files;

pub use adapter::{AdapterRequest, AdapterResult, EventStream, SendError, send};
pub use codec::Credentials;
pub mod quota;
