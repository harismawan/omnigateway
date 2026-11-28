//! Kilo (kilo.ai), served by its codec: OpenAI chat completions plus
//! OpenRouter's reasoning extension, images and PDF file parts carried,
//! always streaming upstream. One URL for both credential types.
pub mod codec;
pub mod decode;
mod identity;
pub mod oauth;
pub mod profile;
pub mod wire;
