//! Shared test helpers.

#![allow(dead_code)]

// One copy for every crate whose tests capture logs (no shared test crate).
#[path = "../../../omni-coord/tests/common/log_capture.rs"]
pub mod log_capture;
